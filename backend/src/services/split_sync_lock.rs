//! One split sync at a time per transaction (#198).
//!
//! A sync searches the provider for an existing expense and creates one when nothing
//! matches. Two syncs of the same transaction that overlap can both search before either
//! creates, and friends then see the expense twice. [`SplitSyncLocks`] closes that gap:
//! the second sync waits, reads the state the first one left, and finds the expense.
//!
//! The lock is a Postgres session advisory lock, so it also covers the worker process,
//! and Postgres frees it by itself if the process holding it dies.

use std::sync::Arc;
use std::time::{Duration, Instant};

use diesel::prelude::*;
use diesel::sql_types::{Bool, Uuid as SqlUuid};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

use crate::db::DbConnection;
use crate::errors::{ApiError, ApiResult};
use crate::{DbPool, db};

const FIRST_RETRY_DELAY: Duration = Duration::from_millis(25);
const MAX_RETRY_DELAY: Duration = Duration::from_millis(500);
/// Waiting longer than this is logged, once per wait.
const SLOW_WAIT: Duration = Duration::from_secs(30);

/// Connections one running sync can use at once: the one holding the lock, one kept
/// open while the provider is called, and one for a query in between.
const CONNECTIONS_PER_SYNC: u32 = 3;

#[derive(QueryableByName)]
struct Answer {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

/// Hands out the per-transaction locks. Clones share the same limit on running syncs.
#[derive(Clone)]
pub struct SplitSyncLocks {
    /// `None` hands out locks that lock nothing.
    pool: Option<DbPool>,
    /// Every held lock keeps a pooled connection, and the sync under it needs more. If
    /// locks could take the whole pool, no sync could finish and release one.
    running: Arc<Semaphore>,
}

impl SplitSyncLocks {
    pub fn new(pool: DbPool) -> Self {
        let limit = (pool.max_size() / CONNECTIONS_PER_SYNC).max(1);
        Self {
            pool: Some(pool),
            running: Arc::new(Semaphore::new(limit as usize)),
        }
    }

    /// Locks for a rehearsal (#114), which sends nothing and so has nothing to protect.
    ///
    /// It must not wait for the real ones: it already holds row locks that the sync it
    /// would wait for may need, and neither could go on.
    pub fn none() -> Self {
        Self {
            pool: None,
            running: Arc::new(Semaphore::new(1)),
        }
    }

    /// Wait until no other sync of this transaction is running, then hold its lock
    /// until the returned guard is dropped.
    ///
    /// Nothing is held between two attempts, so waiting syncs cannot use up the pool.
    /// There is no give-up time: giving up would silently drop an edit's push. The wait
    /// is bounded because the provider HTTP clients time out.
    pub async fn acquire(&self, transaction_id: Uuid) -> ApiResult<SplitSyncLock> {
        let started = Instant::now();
        let mut slow_wait_logged = false;
        let mut delay = FIRST_RETRY_DELAY;
        loop {
            if let Some(lock) = self.try_acquire(transaction_id).await? {
                return Ok(lock);
            }
            if !slow_wait_logged && started.elapsed() > SLOW_WAIT {
                slow_wait_logged = true;
                tracing::warn!(
                    "Still waiting for another split sync of transaction {} to finish",
                    transaction_id
                );
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(MAX_RETRY_DELAY);
        }
    }

    async fn try_acquire(&self, transaction_id: Uuid) -> ApiResult<Option<SplitSyncLock>> {
        let permit = self.running.clone().acquire_owned().await.map_err(|e| {
            tracing::error!("Split sync limiter closed: {}", e);
            ApiError::Internal
        })?;
        let Some(pool) = &self.pool else {
            return Ok(Some(SplitSyncLock {
                transaction_id,
                conn: None,
                _permit: permit,
            }));
        };
        let mut conn = db::get_connection(pool).map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        let answer = diesel::sql_query(
            "SELECT pg_try_advisory_lock(hashtextextended('split_sync:' || $1::text, 198)) AS ok",
        )
        .bind::<SqlUuid, _>(transaction_id)
        .get_result::<Answer>(&mut conn)?;

        // Built only when the lock was taken: dropping the guard releases the lock.
        Ok(answer.ok.then(|| SplitSyncLock {
            transaction_id,
            conn: Some(conn),
            _permit: permit,
        }))
    }
}

/// A held lock. Dropping it releases the lock, also when the sync panics.
pub struct SplitSyncLock {
    transaction_id: Uuid,
    /// The session that owns the lock. It must stay out of the pool while the lock is
    /// held: advisory locks are re-entrant within one session.
    conn: Option<DbConnection>,
    _permit: OwnedSemaphorePermit,
}

impl Drop for SplitSyncLock {
    fn drop(&mut self) {
        let Some(conn) = self.conn.as_mut() else {
            return;
        };
        let released = diesel::sql_query(
            "SELECT pg_advisory_unlock(hashtextextended('split_sync:' || $1::text, 198)) AS ok",
        )
        .bind::<SqlUuid, _>(self.transaction_id)
        .get_result::<Answer>(conn);
        match released {
            Ok(Answer { ok: true }) => {}
            // A broken connection has already lost its session, and the lock with it.
            Ok(_) => tracing::error!(
                "Split sync lock for transaction {} was not held at release",
                self.transaction_id
            ),
            Err(e) => tracing::error!(
                "Failed to release the split sync lock for transaction {}: {}",
                self.transaction_id,
                e
            ),
        }
    }
}
