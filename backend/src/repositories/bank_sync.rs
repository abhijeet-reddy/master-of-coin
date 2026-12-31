use std::collections::{HashMap, HashSet};

use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::bank_sync::BankSyncRecord,
    models::transaction::Transaction,
    repositories::transfer::{CreatedRow, ImportRow, join_transfer_conn, lock_transactions_conn},
    schema::{bank_providers, bank_sync_records, bank_sync_superseded_links, transactions},
};

/// Get all previously-imported external transaction IDs for a bank provider.
/// Used during sync to detect duplicates.
///
/// Excludes sync records where the linked transaction has been soft-deleted
/// (deleted_at IS NOT NULL), so that soft-deleted transactions can be re-imported.
pub async fn find_imported_ids(
    pool: &DbPool,
    bank_provider_id: Uuid,
) -> Result<Vec<String>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        bank_sync_records::table
            .inner_join(
                transactions::table.on(transactions::id
                    .nullable()
                    .eq(bank_sync_records::transaction_id)),
            )
            .filter(bank_sync_records::bank_provider_id.eq(bank_provider_id))
            .filter(transactions::deleted_at.is_null())
            .select(bank_sync_records::external_transaction_id)
            .load::<String>(&mut conn)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Database error loading imported IDs: {}", e);
        ApiError::from(e)
    })
}

/// Which of `transaction_ids` a bank transaction (of any connection) is linked to.
pub async fn find_linked_transaction_ids(
    pool: &DbPool,
    transaction_ids: Vec<Uuid>,
) -> Result<HashSet<Uuid>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || linked_transaction_ids(&mut conn, &transaction_ids))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::InternalWithMessage("Task execution error".to_string())
        })?
        .map_err(|e| {
            tracing::error!("Database error loading linked transactions: {}", e);
            ApiError::from(e)
        })
}

/// [`find_linked_transaction_ids`] on `conn`.
fn linked_transaction_ids(
    conn: &mut PgConnection,
    transaction_ids: &[Uuid],
) -> QueryResult<HashSet<Uuid>> {
    Ok(bank_sync_records::table
        .filter(bank_sync_records::transaction_id.eq_any(transaction_ids))
        .select(bank_sync_records::transaction_id)
        .load::<Option<Uuid>>(conn)?
        .into_iter()
        .flatten()
        .collect())
}

/// The live transactions these bank rows of a connection are linked to:
/// external id -> (transaction, title).
pub async fn find_links(
    pool: &DbPool,
    bank_provider_id: Uuid,
    external_ids: Vec<String>,
) -> Result<HashMap<String, (Uuid, String)>, ApiError> {
    super::in_transaction(pool, "find bank links", move |conn| {
        Ok(bank_sync_records::table
            .inner_join(
                transactions::table.on(transactions::id
                    .nullable()
                    .eq(bank_sync_records::transaction_id)),
            )
            .filter(bank_sync_records::bank_provider_id.eq(bank_provider_id))
            .filter(bank_sync_records::external_transaction_id.eq_any(&external_ids))
            .filter(transactions::deleted_at.is_null())
            .select((
                bank_sync_records::external_transaction_id,
                transactions::id,
                transactions::title,
            ))
            .load::<(String, Uuid, String)>(conn)?
            .into_iter()
            .map(|(external_id, id, title)| (external_id, (id, title)))
            .collect())
    })
    .await
}

/// Title, amount and date of the user's transactions, by id.
pub async fn describe_transactions(
    pool: &DbPool,
    user_id: Uuid,
    transaction_ids: Vec<Uuid>,
) -> Result<HashMap<Uuid, (String, BigDecimal, DateTime<Utc>)>, ApiError> {
    super::in_transaction(pool, "describe transactions", move |conn| {
        Ok(transactions::table
            .filter(transactions::user_id.eq(user_id))
            .filter(transactions::id.eq_any(&transaction_ids))
            .select((
                transactions::id,
                transactions::title,
                transactions::amount,
                transactions::date,
            ))
            .load::<(Uuid, String, BigDecimal, DateTime<Utc>)>(conn)?
            .into_iter()
            .map(|(id, title, amount, date)| (id, (title, amount, date)))
            .collect())
    })
    .await
}

/// One bank transaction the user matched to a transaction they already have.
pub struct LinkExistingRow {
    pub external_id: String,
    pub transaction_id: Uuid,
}

/// Why a [`LinkExistingRow`] was not linked. Nothing is written for such a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkRefusal {
    /// The bank transaction is already linked to a live transaction.
    AlreadyImported,
    /// No such transaction, or it is another user's.
    NotFound,
    /// The transaction was moved to the trash since the review opened.
    Deleted,
    /// The transaction is not on the bank connection's account.
    OtherAccount,
    /// Another bank transaction is linked to it, maybe from this same request.
    TransactionTaken,
}

impl LinkRefusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::AlreadyImported => "Already imported, skipped.",
            Self::NotFound => "The transaction to link to was not found.",
            Self::Deleted => "The transaction to link to is in the trash.",
            Self::OtherAccount => "The transaction to link to is on another account.",
            Self::TransactionTaken => {
                "The transaction to link to is already linked to another bank transaction."
            }
        }
    }
}

/// Outcomes of [`import_linked`], each list parallel to its input.
#[derive(Debug)]
pub struct ImportOutcomes {
    pub links: Vec<Result<(), LinkRefusal>>,
    pub rows: Vec<LinkedImportOutcome>,
}

/// One bank transaction to import: its external ID and the local transaction to create.
pub struct LinkedImportRow {
    pub external_id: String,
    pub row: ImportRow,
}

/// What happened to one [`LinkedImportRow`].
#[derive(Debug)]
pub enum LinkedImportOutcome {
    /// The transaction, its sync record and its transfer or splits (if any) were created
    /// together.
    Created(CreatedRow),
    /// The external ID is already linked to a live transaction; nothing was created.
    AlreadyImported,
    /// Writing the row failed and its savepoint was rolled back (nothing kept).
    Failed(ApiError),
}

/// What to do when writing one row fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowFailure {
    /// Roll back just that row (transaction and record) and carry on.
    SkipRow,
    /// Roll back the whole import.
    AbortAll,
}

/// Import bank transactions so they can never create duplicates (#141).
///
/// Everything runs in one DB transaction that first locks the provider row
/// (`SELECT ... FOR UPDATE`), so concurrent imports for the same connection run
/// one at a time. Already-linked external IDs are loaded live (never from a saved
/// job result) and skipped. Each transaction is created together with its sync
/// record, and its transfer or splits when it has them, inside a savepoint, so a failed
/// write never leaves an unlinked transaction or half a transfer behind.
///
/// `links` attach bank transactions to transactions that already exist (#183).
/// They write only the sync record, never the transaction. Every rule is checked
/// here, after locking the transactions, because the review the user chose from
/// may be stale; a link that breaks one is refused and the other rows go on.
///
/// Returns `None` when the provider does not exist or is not the user's.
pub async fn import_linked(
    pool: &DbPool,
    user_id: Uuid,
    bank_provider_id: Uuid,
    links: Vec<LinkExistingRow>,
    rows: Vec<LinkedImportRow>,
    on_failure: RowFailure,
) -> Result<Option<ImportOutcomes>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        conn.transaction::<_, ApiError, _>(|conn| {
            let locked = bank_providers::table
                .filter(bank_providers::id.eq(bank_provider_id))
                .filter(bank_providers::user_id.eq(user_id))
                .select(bank_providers::account_id)
                .for_update()
                .first::<Uuid>(conn)
                .optional()?;
            let Some(account_id) = locked else {
                return Ok(None);
            };

            let existing: Vec<Uuid> = links
                .iter()
                .map(|l| l.transaction_id)
                .chain(
                    rows.iter()
                        .filter_map(|r| r.row.transfer.as_ref()?.existing_id()),
                )
                .collect();
            lock_transactions_conn(conn, user_id, &existing)?;

            let mut linked: HashSet<String> = live_linked_ids(conn, bank_provider_id)?
                .into_iter()
                .collect();

            let link_outcomes = link_existing(
                conn,
                user_id,
                bank_provider_id,
                account_id,
                links,
                &mut linked,
            )?;

            let mut outcomes = Vec::with_capacity(rows.len());
            for row in rows {
                if linked.contains(&row.external_id) {
                    outcomes.push(LinkedImportOutcome::AlreadyImported);
                    continue;
                }
                let external_id = row.external_id.clone();
                match insert_linked(conn, bank_provider_id, row) {
                    Ok(Some(created)) => {
                        linked.insert(external_id);
                        outcomes.push(LinkedImportOutcome::Created(created));
                    }
                    Ok(None) => outcomes.push(LinkedImportOutcome::AlreadyImported),
                    Err(e) if on_failure == RowFailure::SkipRow => {
                        tracing::warn!("Bank import row {} rolled back: {}", external_id, e);
                        outcomes.push(LinkedImportOutcome::Failed(e));
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(Some(ImportOutcomes {
                links: link_outcomes,
                rows: outcomes,
            }))
        })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Bank import rolled back: {}", e);
        e
    })
}

/// External IDs linked to a live (not soft-deleted) transaction, on `conn`.
fn live_linked_ids(conn: &mut PgConnection, bank_provider_id: Uuid) -> QueryResult<Vec<String>> {
    bank_sync_records::table
        .inner_join(
            transactions::table.on(transactions::id
                .nullable()
                .eq(bank_sync_records::transaction_id)),
        )
        .filter(bank_sync_records::bank_provider_id.eq(bank_provider_id))
        .filter(transactions::deleted_at.is_null())
        .select(bank_sync_records::external_transaction_id)
        .load::<String>(conn)
}

/// Link bank transactions to existing transactions, inside [`import_linked`].
///
/// The transactions are locked in id order first. The provider lock alone does
/// not cover a second connection or a delete arriving at the same moment; two
/// requests for one transaction now run one after the other.
fn link_existing(
    conn: &mut PgConnection,
    user_id: Uuid,
    bank_provider_id: Uuid,
    account_id: Uuid,
    links: Vec<LinkExistingRow>,
    imported: &mut HashSet<String>,
) -> QueryResult<Vec<Result<(), LinkRefusal>>> {
    if links.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = links.iter().map(|l| l.transaction_id).collect();
    // id → (account, in the trash)
    let targets: HashMap<Uuid, (Uuid, bool)> = transactions::table
        .filter(transactions::id.eq_any(&ids))
        .filter(transactions::user_id.eq(user_id))
        .order(transactions::id)
        .select((
            transactions::id,
            transactions::account_id,
            transactions::deleted_at.is_not_null(),
        ))
        .for_update()
        .load::<(Uuid, Uuid, bool)>(conn)?
        .into_iter()
        .map(|(id, account, deleted)| (id, (account, deleted)))
        .collect();
    let mut taken = linked_transaction_ids(conn, &ids)?;

    let mut outcomes = Vec::with_capacity(links.len());
    for link in links {
        let refusal = if imported.contains(&link.external_id) {
            Some(LinkRefusal::AlreadyImported)
        } else {
            match targets.get(&link.transaction_id) {
                None => Some(LinkRefusal::NotFound),
                Some((_, true)) => Some(LinkRefusal::Deleted),
                Some((account, _)) if *account != account_id => Some(LinkRefusal::OtherAccount),
                Some(_) if taken.contains(&link.transaction_id) => {
                    Some(LinkRefusal::TransactionTaken)
                }
                Some(_) => None,
            }
        };
        if let Some(refusal) = refusal {
            outcomes.push(Err(refusal));
            continue;
        }
        if point_record(
            conn,
            bank_provider_id,
            &link.external_id,
            link.transaction_id,
        )? {
            taken.insert(link.transaction_id);
            imported.insert(link.external_id);
            outcomes.push(Ok(()));
        } else {
            outcomes.push(Err(LinkRefusal::AlreadyImported));
        }
    }
    Ok(outcomes)
}

/// Why a row's savepoint was rolled back.
enum RowRollback {
    AlreadyLinked,
    Failed(ApiError),
}

impl From<diesel::result::Error> for RowRollback {
    fn from(e: diesel::result::Error) -> Self {
        RowRollback::Failed(e.into())
    }
}

/// Point the sync record of one bank transaction at `transaction_id`.
///
/// Conflict rule: an existing record is re-pointed only when its transaction is
/// soft-deleted (re-importing a deleted transaction keeps working). If it still
/// points at a live transaction nothing changes and this returns `false`. The
/// unique `(bank_provider_id, external_transaction_id)` constraint stays the
/// final check.
fn point_record(
    conn: &mut PgConnection,
    bank_provider_id: Uuid,
    external_id: &str,
    transaction_id: Uuid,
) -> QueryResult<bool> {
    // The record as it was, so a re-point can remember what it took over.
    let previous = bank_sync_records::table
        .filter(bank_sync_records::bank_provider_id.eq(bank_provider_id))
        .filter(bank_sync_records::external_transaction_id.eq(external_id))
        .select((bank_sync_records::id, bank_sync_records::transaction_id))
        .first::<(Uuid, Option<Uuid>)>(conn)
        .optional()?;

    // Rows affected: 1 when inserted or re-pointed, 0 when the existing
    // record still points at a live transaction.
    let linked = diesel::sql_query(
        "INSERT INTO bank_sync_records (bank_provider_id, external_transaction_id, transaction_id) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (bank_provider_id, external_transaction_id) DO UPDATE \
         SET transaction_id = EXCLUDED.transaction_id, imported_at = NOW() \
         WHERE bank_sync_records.transaction_id IS NULL \
            OR EXISTS (SELECT 1 FROM transactions t \
                       WHERE t.id = bank_sync_records.transaction_id \
                         AND t.deleted_at IS NOT NULL)",
    )
    .bind::<diesel::sql_types::Uuid, _>(bank_provider_id)
    .bind::<diesel::sql_types::Text, _>(external_id)
    .bind::<diesel::sql_types::Uuid, _>(transaction_id)
    .execute(conn)?;

    if linked == 0 {
        return Ok(false);
    }
    // A re-point took the link from a trashed transaction: remember that, so
    // restoring it later can't leave two live copies of one bank row (#58).
    if let Some((record_id, Some(old_txn))) = previous {
        supersede(conn, old_txn, record_id)?;
    }
    Ok(true)
}

/// Create one transaction, its sync record and its transfer or splits inside a savepoint.
///
/// When the bank transaction is already linked to a live transaction (see
/// [`point_record`]) the new transaction is rolled back and this is `Ok(None)`.
fn insert_linked(
    conn: &mut PgConnection,
    bank_provider_id: Uuid,
    LinkedImportRow { external_id, row }: LinkedImportRow,
) -> Result<Option<CreatedRow>, ApiError> {
    let result = conn.transaction::<_, RowRollback, _>(|conn| {
        row.splits
            .check(conn)
            .map_err(|e| RowRollback::Failed(e.about(&row.transaction.title)))?;
        let created = diesel::insert_into(transactions::table)
            .values(&row.transaction)
            .get_result::<Transaction>(conn)?;

        if !point_record(conn, bank_provider_id, &external_id, created.id)? {
            return Err(RowRollback::AlreadyLinked);
        }
        if let Some(other) = row.transfer {
            join_transfer_conn(conn, &created, other)
                .map_err(|e| RowRollback::Failed(e.about(&created.title)))?;
        }
        let splits = row
            .splits
            .write(conn, &created)
            .map_err(RowRollback::Failed)?;
        Ok(CreatedRow {
            transaction: created,
            splits,
        })
    });

    match result {
        Ok(created) => Ok(Some(created)),
        Err(RowRollback::AlreadyLinked) => Ok(None),
        Err(RowRollback::Failed(e)) => Err(e),
    }
}

/// Note that `transaction_id` lost the link held by `record_id` to a re-import.
fn supersede(conn: &mut PgConnection, transaction_id: Uuid, record_id: Uuid) -> QueryResult<()> {
    diesel::insert_into(bank_sync_superseded_links::table)
        .values((
            bank_sync_superseded_links::transaction_id.eq(transaction_id),
            bank_sync_superseded_links::bank_sync_record_id.eq(record_id),
        ))
        .on_conflict(bank_sync_superseded_links::transaction_id)
        .do_update()
        .set((
            bank_sync_superseded_links::bank_sync_record_id.eq(record_id),
            bank_sync_superseded_links::superseded_at.eq(diesel::dsl::now),
        ))
        .execute(conn)
        .map(|_| ())
}

/// Why a restore was rolled back.
enum RestoreRollback {
    Refused,
    Db(diesel::result::Error),
}

impl From<diesel::result::Error> for RestoreRollback {
    fn from(e: diesel::result::Error) -> Self {
        RestoreRollback::Db(e)
    }
}

/// Shown when a restore would give one bank transaction two live copies.
pub const RESTORE_REIMPORTED_MESSAGE: &str = "This transaction was imported again from your bank after you deleted it. Delete the newer copy first if you want this one back.";

/// Restore soft-deleted transactions together with their bank links (#58).
///
/// A transaction whose bank link was taken over by a re-import (see
/// `bank_sync_superseded_links`) gets the link back when the newer copy is in
/// the trash too. While the newer copy is live the restore is refused with
/// [`ApiError::Conflict`] and nothing changes, so one bank transaction never has
/// two live copies. Transactions that were never re-imported restore as before.
///
/// Runs in one DB transaction that locks the affected connections first, the
/// same lock imports take, so a restore and an import can't interleave.
pub async fn restore_with_bank_links(
    pool: &DbPool,
    transaction_ids: Vec<Uuid>,
) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    let result = tokio::task::spawn_blocking(move || {
        conn.transaction::<_, RestoreRollback, _>(|conn| {
            let mut provider_ids: Vec<Uuid> = bank_sync_superseded_links::table
                .inner_join(bank_sync_records::table)
                .filter(bank_sync_superseded_links::transaction_id.eq_any(&transaction_ids))
                .select(bank_sync_records::bank_provider_id)
                .load(conn)?;
            provider_ids.sort();
            provider_ids.dedup();
            if !provider_ids.is_empty() {
                bank_providers::table
                    .filter(bank_providers::id.eq_any(&provider_ids))
                    .order(bank_providers::id)
                    .select(bank_providers::id)
                    .for_update()
                    .load::<Uuid>(conn)?;
            }

            // Re-read under the lock: (restoring txn, record id, record's txn now).
            let superseded: Vec<(Uuid, Uuid, Option<Uuid>)> = bank_sync_superseded_links::table
                .inner_join(bank_sync_records::table)
                .filter(bank_sync_superseded_links::transaction_id.eq_any(&transaction_ids))
                .select((
                    bank_sync_superseded_links::transaction_id,
                    bank_sync_records::id,
                    bank_sync_records::transaction_id,
                ))
                .load(conn)?;

            for (restoring, record_id, holder) in superseded {
                if let Some(holder) = holder.filter(|h| *h != restoring) {
                    let holder_live = transactions::table
                        .find(holder)
                        .select(transactions::deleted_at.is_null())
                        .first::<bool>(conn)?;
                    if holder_live && !transaction_ids.contains(&holder) {
                        return Err(RestoreRollback::Refused);
                    }
                    supersede(conn, holder, record_id)?;
                }
                diesel::update(bank_sync_records::table.find(record_id))
                    .set(bank_sync_records::transaction_id.eq(Some(restoring)))
                    .execute(conn)?;
                diesel::delete(bank_sync_superseded_links::table.find(restoring)).execute(conn)?;
            }

            diesel::update(transactions::table.filter(transactions::id.eq_any(&transaction_ids)))
                .set((
                    transactions::is_deleted.eq(false),
                    transactions::deleted_at.eq(None::<chrono::DateTime<chrono::Utc>>),
                ))
                .execute(conn)?;
            Ok(())
        })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?;

    match result {
        Ok(()) => Ok(()),
        Err(RestoreRollback::Refused) => {
            Err(ApiError::Conflict(RESTORE_REIMPORTED_MESSAGE.to_string()))
        }
        Err(RestoreRollback::Db(e)) => {
            tracing::error!("Database error restoring transactions: {}", e);
            Err(ApiError::from(e))
        }
    }
}

/// List all sync records for a bank provider
pub async fn find_by_provider(
    pool: &DbPool,
    bank_provider_id: Uuid,
) -> Result<Vec<BankSyncRecord>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        bank_sync_records::table
            .filter(bank_sync_records::bank_provider_id.eq(bank_provider_id))
            .order(bank_sync_records::imported_at.desc())
            .load::<BankSyncRecord>(&mut conn)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Database error: {}", e);
        ApiError::from(e)
    })
}
