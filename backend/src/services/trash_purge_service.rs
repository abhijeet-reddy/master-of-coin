//! The worker's daily purge of the trash (#163).
//!
//! A transaction that has sat in the trash past the retention period is permanently
//! deleted the same way the user's own permanent delete does it
//! (`DELETE /transactions/:id?is_permanent=true`, #116):
//!
//! 1. Any remote delete still owed is finished first: the soft delete's (its records
//!    are `failed` after a provider outage) and an un-split's (released records). The
//!    sync records cascade with the splits and are MOC's only pointer to the remote
//!    expense, so while such a delete still fails the transaction is KEPT in the trash
//!    with the failed record visible, and the next day's purge tries again
//!    (PRINCIPLES.md 1, corollary 2).
//! 2. Then [`transaction_service::permanent_delete_transaction`] removes the splits,
//!    debt metadata, transfer link and transaction(s) in ONE DB transaction, so a
//!    failure part-way leaves nothing half-deleted.

use chrono::{DateTime, Utc};
use std::collections::HashSet;
use uuid::Uuid;

use crate::{
    DbPool, errors::ApiError, repositories, services::split_sync_service::SplitSyncService,
    services::transaction_service,
};

/// What one purge run did. A transaction counts once; a transfer counts as both sides.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PurgeOutcome {
    /// Permanently deleted.
    pub purged: usize,
    /// Kept in the trash because a remote delete is still owed and failed again.
    pub kept_owed_remote_delete: usize,
    /// Kept in the trash because the local delete failed (rolled back as a whole).
    pub failed: usize,
}

/// Permanently delete every transaction trashed before `cutoff`.
///
/// `split_sync` is the service that finishes owed remote deletes. With `None` (no
/// split providers wired) a transaction that still has records is purged as before;
/// production always passes the worker's service.
pub async fn purge_expired_soft_deleted(
    pool: &DbPool,
    split_sync: Option<&SplitSyncService>,
    cutoff: DateTime<Utc>,
) -> Result<PurgeOutcome, ApiError> {
    let expired = repositories::transaction::find_expired_soft_deleted(pool, cutoff).await?;

    let mut outcome = PurgeOutcome::default();
    let mut processed: HashSet<Uuid> = HashSet::new();

    for txn in &expired {
        if processed.contains(&txn.id) {
            continue;
        }

        // A transfer is deleted as a pair, so both sides are settled together.
        let ids = match repositories::transfer::find_transfer_by_transaction_id(pool, txn.id).await
        {
            Ok(Some(transfer)) => vec![transfer.from_transaction_id, transfer.to_transaction_id],
            Ok(None) => vec![txn.id],
            Err(e) => {
                tracing::error!(
                    "Trash purge: could not check transaction {} for a transfer: {}",
                    txn.id,
                    e
                );
                processed.insert(txn.id);
                outcome.failed += 1;
                continue;
            }
        };
        processed.extend(ids.iter().copied());

        if let Some(service) = split_sync
            && let Err(reason) = finish_owed_remote_deletes(service, &ids).await
        {
            tracing::warn!(
                "Trash purge: kept transaction {} in the trash, a remote delete is still owed: {}",
                txn.id,
                reason
            );
            outcome.kept_owed_remote_delete += ids.len();
            continue;
        }

        match transaction_service::permanent_delete_transaction(pool, txn.id, txn.user_id).await {
            Ok(()) => {
                tracing::info!("Trash purge: permanently deleted {:?}", ids);
                outcome.purged += ids.len();
            }
            Err(e) => {
                tracing::error!(
                    "Trash purge: permanent delete of {:?} failed and was rolled back: {}",
                    ids,
                    e
                );
                outcome.failed += ids.len();
            }
        }
    }

    Ok(outcome)
}

/// Finish every remote delete the transactions still owe, exactly as the user's
/// permanent delete does. Each call records its own outcome on the sync records
/// (`deleted`, or `failed` with the reason); the first failure is returned.
async fn finish_owed_remote_deletes(
    service: &SplitSyncService,
    ids: &[Uuid],
) -> Result<(), ApiError> {
    let mut first_error = None;
    for &id in ids {
        let soft = service.on_transaction_soft_deleted(id).await;
        let released = service.release_expenses(id).await;
        if let Err(e) = soft.and(released) {
            first_error.get_or_insert(e);
        }
    }
    match first_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
