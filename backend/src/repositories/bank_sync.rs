use std::collections::HashSet;

use diesel::prelude::*;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::bank_sync::BankSyncRecord,
    models::transaction::{NewTransaction, Transaction},
    schema::{bank_providers, bank_sync_records, transactions},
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

/// One bank transaction to import: its external ID and the local transaction to create.
pub struct LinkedImportRow {
    pub external_id: String,
    pub transaction: NewTransaction,
}

/// What happened to one [`LinkedImportRow`].
#[derive(Debug)]
pub enum LinkedImportOutcome {
    /// The transaction and its sync record were created together.
    Created(Transaction),
    /// The external ID is already linked to a live transaction; nothing was created.
    AlreadyImported,
    /// Writing the row failed and its savepoint was rolled back (nothing kept).
    Failed(String),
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
/// record inside a savepoint, so a failed record write never leaves an unlinked
/// transaction behind.
///
/// Returns `None` when the provider does not exist or is not the user's.
/// Outcomes are parallel to `rows`.
pub async fn import_linked(
    pool: &DbPool,
    user_id: Uuid,
    bank_provider_id: Uuid,
    rows: Vec<LinkedImportRow>,
    on_failure: RowFailure,
) -> Result<Option<Vec<LinkedImportOutcome>>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        conn.transaction::<_, diesel::result::Error, _>(|conn| {
            let locked = bank_providers::table
                .filter(bank_providers::id.eq(bank_provider_id))
                .filter(bank_providers::user_id.eq(user_id))
                .select(bank_providers::id)
                .for_update()
                .first::<Uuid>(conn)
                .optional()?;
            if locked.is_none() {
                return Ok(None);
            }

            let mut linked: HashSet<String> = live_linked_ids(conn, bank_provider_id)?
                .into_iter()
                .collect();

            let mut outcomes = Vec::with_capacity(rows.len());
            for row in rows {
                if linked.contains(&row.external_id) {
                    outcomes.push(LinkedImportOutcome::AlreadyImported);
                    continue;
                }
                match insert_linked(conn, bank_provider_id, &row.external_id, row.transaction) {
                    Ok(Some(created)) => {
                        linked.insert(row.external_id);
                        outcomes.push(LinkedImportOutcome::Created(created));
                    }
                    Ok(None) => outcomes.push(LinkedImportOutcome::AlreadyImported),
                    Err(e) if on_failure == RowFailure::SkipRow => {
                        tracing::warn!("Bank import row {} rolled back: {}", row.external_id, e);
                        outcomes.push(LinkedImportOutcome::Failed(e.to_string()));
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(Some(outcomes))
        })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Database error importing bank transactions: {}", e);
        ApiError::from(e)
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

/// Why a row's savepoint was rolled back.
enum RowRollback {
    AlreadyLinked,
    Db(diesel::result::Error),
}

impl From<diesel::result::Error> for RowRollback {
    fn from(e: diesel::result::Error) -> Self {
        RowRollback::Db(e)
    }
}

/// Create one transaction and its sync record inside a savepoint.
///
/// Conflict rule: an existing record is re-pointed only when its transaction is
/// soft-deleted (re-importing a deleted transaction keeps working). If it still
/// points at a live transaction, the row counts as already imported and the new
/// transaction is rolled back (`Ok(None)`). The unique
/// `(bank_provider_id, external_transaction_id)` constraint stays the final check.
fn insert_linked(
    conn: &mut PgConnection,
    bank_provider_id: Uuid,
    external_id: &str,
    new_txn: NewTransaction,
) -> QueryResult<Option<Transaction>> {
    let result = conn.transaction::<_, RowRollback, _>(|conn| {
        let created = diesel::insert_into(transactions::table)
            .values(&new_txn)
            .get_result::<Transaction>(conn)?;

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
        .bind::<diesel::sql_types::Uuid, _>(created.id)
        .execute(conn)?;

        if linked == 0 {
            return Err(RowRollback::AlreadyLinked);
        }
        Ok(created)
    });

    match result {
        Ok(created) => Ok(Some(created)),
        Err(RowRollback::AlreadyLinked) => Ok(None),
        Err(RowRollback::Db(e)) => Err(e),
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
