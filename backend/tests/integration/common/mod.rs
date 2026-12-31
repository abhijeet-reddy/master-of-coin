// Re-export all helper modules for use in tests
pub mod auth_helpers;
pub mod factories;
pub mod request_helpers;
pub mod split_choice;
pub mod test_server;

// Re-export commonly used items
pub use auth_helpers::*;
pub use factories::*;
pub use request_helpers::*;
#[allow(unused_imports)]
pub use split_choice::*;
pub use test_server::*;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use diesel::PgConnection;
use diesel::prelude::*;
use diesel::r2d2::{self, ConnectionManager};
use master_of_coin_backend::DbPool;
use master_of_coin_backend::models::{NewUser, User};
use master_of_coin_backend::schema::users;
use uuid::Uuid;

/// Helper function to get a test database URL
pub fn get_test_database_url() -> String {
    // Load .env file from current directory
    dotenvy::from_filename(".env").ok();
    std::env::var("DATABASE_URL").expect("DATABASE_URL must be set for integration tests")
}

/// How many connection pools this process has actually constructed.
///
/// Exists to be ASSERTED, not inspected: `api::test_harness` pins it at exactly 1.
///
/// The suite used to build a fresh pool per call site: 62 calls to `get_test_db_pool`
/// plus 426 to `create_test_server`, so 488 pools per run, each `max_size(5)`.
///
/// The mechanism, read out of r2d2 0.8.10 rather than guessed, because the obvious guess
/// is wrong in a way that matters:
///
/// - `Builder::min_idle` defaults to `None` (`config.rs:57`).
/// - `Pool::build` calls `wait_for_initialization`, which blocks until
///   `num_conns == min_idle.unwrap_or(max_size)` (`lib.rs:391-404`).
/// - So with `min_idle` unset, every `build()` BLOCKED until all 5 of its connections
///   were established, with the default 30s `connection_timeout` as its budget.
/// - On timeout it returns `Error(internals.last_error.take())`, i.e. `Error(None)`: a
///   timeout carrying no inner cause. That is exactly what the panics showed.
///
/// ⛔ IT WAS NOT `max_connections` EXHAUSTION, and do not "fix" it by raising that.
/// Postgres allowed 300, the measured peak during a failing run was 111, and
/// "too many clients" appears zero times in six full run logs. The binding constraint was
/// `build()`'s own 30s wait for five connections while hundreds of short-lived pools
/// churned establishments: roughly 488 x 5 = 2,440 connections opened per run, cumulative,
/// where this now opens 4.
///
/// Whichever test was unlucky panicked with "Failed to create test database pool" BEFORE
/// reaching any application code.
///
/// Measured before this changed: 5 of 6 full runs red, 6 different victim tests, every
/// one panicking at `common/mod.rs` or `common/test_server.rs`. The failure rate tracked
/// load (the one green run was also the fastest), which is why it survived so long: the
/// victim moved every time, so it read as an unrelated flaky test rather than as one bug.
static POOL_BUILDS: AtomicUsize = AtomicUsize::new(0);

/// The one pool. See [`get_test_db_pool`].
static TEST_POOL: OnceLock<DbPool> = OnceLock::new();

/// The process-wide test database pool, for tests needing direct DB access outside the
/// TestServer (e.g. to clean up created rows, or to assert stored rows by value).
///
/// ONE pool, shared by every test in the binary. `DbPool` is an `r2d2::Pool`, which is an
/// `Arc` internally, so cloning hands out another handle to the same connections rather
/// than opening more.
///
/// ⛔ DO NOT reintroduce a per-call `Pool::builder()`, and do not "match" this config in a
/// second function. That duplication WAS the defect: there were two copies of these six
/// lines, so raising the size in one would not have touched the other.
/// `test_pool_builds()` is asserted to be exactly 1, so a per-call builder goes red.
///
/// `min_idle(Some(4))` is load-bearing rather than tuning. Without it, `build()` would
/// block until all 64 connections existed (see `POOL_BUILDS` for the r2d2 code path);
/// with it, `build()` returns once 4 do. That removes the eager-population wait that was
/// the actual failure, rather than merely making it rarer.
///
/// ⛔ Raising `max_size` WITHOUT setting `min_idle` would make this one build wait for all
/// of `max_size` and reintroduce the same timeout, in a single place where it would fail
/// every run rather than occasionally. That hazard is ASSERTED, not merely described:
/// `api::test_harness` checks `min_idle()` is `Some` and small. A comment claiming an
/// invariant holds is a wish; the test is the mechanism.
pub fn get_test_db_pool() -> DbPool {
    TEST_POOL
        .get_or_init(|| {
            POOL_BUILDS.fetch_add(1, Ordering::SeqCst);
            let database_url = get_test_database_url();
            let manager = ConnectionManager::<PgConnection>::new(database_url);
            r2d2::Pool::builder()
                .max_size(64)
                .min_idle(Some(4))
                .build(manager)
                .expect("Failed to create test database pool")
        })
        .clone()
}

/// How many pools have been built: 1 once anything has asked for the pool.
pub fn test_pool_builds() -> usize {
    POOL_BUILDS.load(Ordering::SeqCst)
}

/// Hard-delete a test user by id. Cascades to schedules, background_jobs,
/// accounts, transactions, etc. via `ON DELETE CASCADE` foreign keys.
///
/// Use via [`UserCleanup`] so cleanup runs even if the test panics partway.
pub fn cleanup_test_user(pool: &DbPool, user_id: Uuid) {
    let mut conn = match pool.get() {
        Ok(c) => c,
        Err(_) => return,
    };
    let _ = diesel::delete(users::table.find(user_id)).execute(&mut conn);
}

/// RAII guard that hard-deletes a test user on drop. Keeps the per-test call
/// site to one line and ensures cleanup survives assertion panics, preventing
/// leaked rows from blocking the worker queue (issue #56).
///
/// This is the only way to clean up. Tests run in parallel on one shared database, so
/// never delete rows a test did not create: a helper that emptied `users` made random
/// other tests fail (#156). `database::test_cleanup` keeps it that way.
pub struct UserCleanup {
    pub pool: DbPool,
    pub user_id: Uuid,
}

impl Drop for UserCleanup {
    fn drop(&mut self) {
        cleanup_test_user(&self.pool, self.user_id);
    }
}

/// Helper function to create a test user with unique suffix
/// The suffix is combined with a UUID to ensure global uniqueness across parallel test runs
pub fn create_test_user(
    conn: &mut PgConnection,
    suffix: &str,
) -> Result<User, diesel::result::Error> {
    let unique_id = Uuid::new_v4().to_string();
    let short_uuid = &unique_id[..8];

    let new_user = NewUser {
        username: format!("testuser_{}_{}", suffix, short_uuid),
        email: format!("test_{}_{}@example.com", suffix, short_uuid),
        password_hash: "hashed_password".to_string(),
        name: format!("Test User {}", suffix),
    };

    diesel::insert_into(users::table)
        .values(&new_user)
        .get_result(conn)
}

/// Fault injection for atomicity tests (#116): while this guard lives, one kind of
/// write (`"INSERT"`, `"UPDATE"` or `"DELETE"`) on `table` raises an exception for the
/// rows matching `condition`, a PL/pgSQL boolean over `NEW`/`OLD`.
///
/// Scope the condition to ids the test created itself (its user, person, split...),
/// so tests running in parallel on the shared database never see the failure. The
/// trigger and its function are dropped when the guard drops, panics included.
pub struct InjectedWriteFailure {
    pool: DbPool,
    name: String,
    table: &'static str,
}

impl InjectedWriteFailure {
    pub fn new(pool: &DbPool, operation: &str, table: &'static str, condition: &str) -> Self {
        let name = format!("moc_test_fail_{}", Uuid::new_v4().simple());
        let mut conn = pool.get().expect("Failed to get DB connection");
        diesel::sql_query(format!(
            "CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $fn$ \
             BEGIN \
               IF {condition} THEN RAISE EXCEPTION 'injected write failure ({name})'; END IF; \
               IF TG_OP = 'DELETE' THEN RETURN OLD; END IF; \
               RETURN NEW; \
             END $fn$"
        ))
        .execute(&mut conn)
        .expect("create the failure function");
        diesel::sql_query(format!(
            "CREATE TRIGGER {name} BEFORE {operation} ON {table} \
             FOR EACH ROW EXECUTE FUNCTION {name}()"
        ))
        .execute(&mut conn)
        .expect("create the failure trigger");
        Self {
            pool: pool.clone(),
            name,
            table,
        }
    }
}

impl Drop for InjectedWriteFailure {
    fn drop(&mut self) {
        if let Ok(mut conn) = self.pool.get() {
            // Two guards dropped at the same moment can deadlock on the table, and Postgres
            // then refuses one of them. Its trigger would fail the rest of the test.
            let drop_trigger = format!("DROP TRIGGER IF EXISTS {} ON {}", self.name, self.table);
            for _ in 0..5 {
                if diesel::sql_query(&drop_trigger).execute(&mut conn).is_ok() {
                    break;
                }
            }
            let _ = diesel::sql_query(format!("DROP FUNCTION IF EXISTS {}()", self.name))
                .execute(&mut conn);
        }
    }
}
