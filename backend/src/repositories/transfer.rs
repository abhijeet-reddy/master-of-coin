use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use std::collections::HashMap;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::{
        TransactionResponse, TransactionSplit,
        transaction::{NewTransaction, Transaction},
        transfer::{NewTransfer, Transfer, TransferInfo},
    },
    schema::{accounts, transaction_splits, transactions, transfers},
    services::transaction_rules::SplitPlan,
};

/// Atomically create two transactions and a transfer linking them.
///
/// Uses a single DB connection with `conn.transaction()` so that if any
/// INSERT fails the entire operation is rolled back.
pub async fn create_transfer_atomic(
    pool: &DbPool,
    from_txn: NewTransaction,
    to_txn: NewTransaction,
    exchange_rate: BigDecimal,
) -> Result<(Transfer, Transaction, Transaction), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        conn.transaction(|conn| {
            // 1. Insert the from-side transaction
            let from_transaction: Transaction = diesel::insert_into(transactions::table)
                .values(&from_txn)
                .get_result(conn)?;

            // 2. Insert the to-side transaction
            let to_transaction: Transaction = diesel::insert_into(transactions::table)
                .values(&to_txn)
                .get_result(conn)?;

            // 3. Insert the transfer row linking both transactions
            let new_transfer = NewTransfer {
                from_transaction_id: from_transaction.id,
                to_transaction_id: to_transaction.id,
                exchange_rate,
            };

            let transfer: Transfer = diesel::insert_into(transfers::table)
                .values(&new_transfer)
                .get_result(conn)?;

            Ok((transfer, from_transaction, to_transaction))
        })
        .map_err(|e: diesel::result::Error| {
            tracing::error!("Failed to create transfer atomically: {}", e);
            ApiError::from(e)
        })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// The other side of a transfer that a transaction is joined into.
#[derive(Debug, Clone)]
pub enum OtherLeg {
    /// Create it on `account_id`. `amount` is signed. Category, date and notes
    /// are copied from the transaction being joined.
    New {
        account_id: Uuid,
        title: String,
        amount: BigDecimal,
        exchange_rate: BigDecimal,
    },
    /// Link a transaction that already exists on `account_id`, leaving it as it is.
    Existing {
        account_id: Uuid,
        transaction_id: Uuid,
    },
}

impl OtherLeg {
    /// The existing transaction it links, if any.
    pub fn existing_id(&self) -> Option<Uuid> {
        match self {
            Self::New { .. } => None,
            Self::Existing { transaction_id, .. } => Some(*transaction_id),
        }
    }
}

/// Lock the user's transactions among `ids`, in id order, so requests that need
/// the same ones wait for each other instead of deadlocking.
pub fn lock_transactions_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    ids: &[Uuid],
) -> QueryResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    transactions::table
        .filter(transactions::id.eq_any(ids))
        .filter(transactions::user_id.eq(user_id))
        .order(transactions::id)
        .select(transactions::id)
        .for_update()
        .load::<Uuid>(conn)
        .map(|_| ())
}

/// Make `original` one side of a transfer. Returns the transfer and the other side.
///
/// The one place that does this, for convert-to-transfer and for imports. The
/// sign of `original` decides the direction: negative is the from side. Runs on
/// the caller's DB transaction, so an error must roll that back.
///
/// Everything about existing transactions is checked here, after locking them,
/// because the user may have picked from a list that is out of date.
pub fn join_transfer_conn(
    conn: &mut PgConnection,
    original: &Transaction,
    other: OtherLeg,
) -> Result<(Transfer, Transaction), ApiError> {
    let zero = BigDecimal::from(0);
    let original_is_source = original.amount < zero;

    let mut ids = vec![original.id];
    ids.extend(other.existing_id());
    lock_transactions_conn(conn, original.user_id, &ids)?;
    if find_transfer_by_transaction_id_conn(conn, original.id)?.is_some() {
        return Err(ApiError::Validation(
            "Transaction is already part of a transfer".to_string(),
        ));
    }
    if super::transaction_part::exist_conn(conn, original.id)? {
        return Err(ApiError::Validation(
            "Cannot convert a transaction divided between categories into a transfer. Give it \
             one category first."
                .to_string(),
        ));
    }

    let (counterpart, exchange_rate) = match other {
        OtherLeg::New {
            account_id,
            title,
            amount,
            exchange_rate,
        } => {
            let new_leg = NewTransaction {
                user_id: original.user_id,
                account_id,
                category_id: original.category_id,
                title,
                amount,
                date: original.date,
                notes: original.notes.clone(),
                split_group_id: None,
            };
            let created: Transaction = diesel::insert_into(transactions::table)
                .values(&new_leg)
                .get_result(conn)?;
            (created, exchange_rate)
        }
        OtherLeg::Existing {
            account_id,
            transaction_id,
        } => (
            linkable_counterpart_conn(conn, original, account_id, transaction_id)?,
            // The legs keep their own amounts, so there is no rate to record.
            BigDecimal::from(1),
        ),
    };

    let (from_transaction_id, to_transaction_id) = if original_is_source {
        (original.id, counterpart.id)
    } else {
        (counterpart.id, original.id)
    };
    let transfer: Transfer = diesel::insert_into(transfers::table)
        .values(&NewTransfer {
            from_transaction_id,
            to_transaction_id,
            exchange_rate,
        })
        .get_result(conn)?;
    Ok((transfer, counterpart))
}

/// Load the existing transaction `original` should be linked to, or say why it
/// can't be: it must be the user's, on `account_id`, live, of the opposite sign,
/// without splits and not in a transfer yet.
fn linkable_counterpart_conn(
    conn: &mut PgConnection,
    original: &Transaction,
    account_id: Uuid,
    transaction_id: Uuid,
) -> Result<Transaction, ApiError> {
    if transaction_id == original.id {
        return Err(ApiError::Validation(
            "Cannot link a transaction to itself".to_string(),
        ));
    }
    let counterpart: Transaction = transactions::table
        .find(transaction_id)
        .filter(transactions::is_deleted.eq(false))
        .first(conn)
        .optional()?
        .ok_or_else(|| {
            ApiError::NotFound(
                "Counterpart transaction not found, it may be in the trash".to_string(),
            )
        })?;
    if counterpart.user_id != original.user_id {
        return Err(ApiError::Unauthorized(
            "Counterpart transaction does not belong to user".to_string(),
        ));
    }
    if counterpart.account_id != account_id {
        return Err(ApiError::Validation(
            "Counterpart transaction is not in the chosen account".to_string(),
        ));
    }

    // Two outflows (or two inflows) are not a transfer.
    let zero = BigDecimal::from(0);
    if counterpart.amount == zero || (counterpart.amount < zero) == (original.amount < zero) {
        return Err(ApiError::Validation(
            "Counterpart transaction must have the opposite sign to the original".to_string(),
        ));
    }
    if find_transfer_by_transaction_id_conn(conn, transaction_id)?.is_some() {
        return Err(ApiError::Validation(
            "Counterpart transaction is already part of a transfer".to_string(),
        ));
    }
    let splits: i64 = transaction_splits::table
        .filter(transaction_splits::transaction_id.eq(transaction_id))
        .count()
        .get_result(conn)?;
    if splits > 0 {
        return Err(ApiError::Validation(
            "Cannot link a transaction with splits into a transfer".to_string(),
        ));
    }
    if super::transaction_part::exist_conn(conn, transaction_id)? {
        return Err(ApiError::Validation(
            "Cannot link a transaction divided between categories into a transfer".to_string(),
        ));
    }
    Ok(counterpart)
}

/// One transaction to import. It is one side of a transfer, or split, or neither.
#[derive(Debug)]
pub struct ImportRow {
    pub transaction: NewTransaction,
    /// Also make it one side of a transfer (#184).
    pub transfer: Option<OtherLeg>,
    pub splits: SplitPlan,
}

impl ImportRow {
    /// Nothing but the transaction itself to write.
    pub fn is_plain(&self) -> bool {
        self.transfer.is_none() && self.splits.is_empty()
    }
}

/// An imported transaction and its split rows.
#[derive(Debug)]
pub struct CreatedRow {
    pub transaction: Transaction,
    pub splits: Option<Vec<TransactionSplit>>,
}

impl From<CreatedRow> for TransactionResponse {
    fn from(row: CreatedRow) -> Self {
        let mut response = TransactionResponse::from(row.transaction);
        response.splits = row
            .splits
            .map(|splits| splits.into_iter().map(Into::into).collect());
        response
    }
}

/// Create transactions, some of them as one side of a transfer or split with people,
/// all or nothing.
pub async fn create_rows(
    pool: &DbPool,
    user_id: Uuid,
    rows: Vec<ImportRow>,
) -> Result<Vec<CreatedRow>, ApiError> {
    super::in_transaction(pool, "create rows", move |conn| {
        let existing: Vec<Uuid> = rows
            .iter()
            .filter_map(|row| row.transfer.as_ref()?.existing_id())
            .collect();
        lock_transactions_conn(conn, user_id, &existing)?;

        let mut created = Vec::with_capacity(rows.len());
        for row in rows {
            row.splits
                .check(conn)
                .map_err(|e| e.about(&row.transaction.title))?;
            let transaction: Transaction = diesel::insert_into(transactions::table)
                .values(&row.transaction)
                .get_result(conn)?;
            if let Some(other) = row.transfer {
                join_transfer_conn(conn, &transaction, other)
                    .map_err(|e| e.about(&transaction.title))?;
            }
            let splits = row.splits.write(conn, &transaction)?;
            created.push(CreatedRow {
                transaction,
                splits,
            });
        }
        Ok(created)
    })
    .await
}

/// Return the subset of the given transaction IDs that already belong to a
/// transfer (as either the from or to leg). Used to exclude already-linked
/// rows from convert-to-transfer candidate results.
pub async fn transaction_ids_in_transfers(
    pool: &DbPool,
    transaction_ids: &[Uuid],
) -> Result<std::collections::HashSet<Uuid>, ApiError> {
    if transaction_ids.is_empty() {
        return Ok(std::collections::HashSet::new());
    }
    let ids = transaction_ids.to_vec();
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        let rows: Vec<(Uuid, Uuid)> = transfers::table
            .filter(
                transfers::from_transaction_id
                    .eq_any(&ids)
                    .or(transfers::to_transaction_id.eq_any(&ids)),
            )
            .select((transfers::from_transaction_id, transfers::to_transaction_id))
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to query transaction ids in transfers: {}", e);
                ApiError::from(e)
            })?;

        let requested: std::collections::HashSet<Uuid> = ids.into_iter().collect();
        let mut linked = std::collections::HashSet::new();
        for (from_id, to_id) in rows {
            if requested.contains(&from_id) {
                linked.insert(from_id);
            }
            if requested.contains(&to_id) {
                linked.insert(to_id);
            }
        }
        Ok(linked)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Find a transfer by either of its linked transaction IDs.
///
/// Returns `None` if the transaction is not part of a transfer.
pub async fn find_transfer_by_transaction_id(
    pool: &DbPool,
    transaction_id: Uuid,
) -> Result<Option<Transfer>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        find_transfer_by_transaction_id_conn(&mut conn, transaction_id)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// [`find_transfer_by_transaction_id`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn find_transfer_by_transaction_id_conn(
    conn: &mut PgConnection,
    transaction_id: Uuid,
) -> Result<Option<Transfer>, ApiError> {
    transfers::table
        .filter(
            transfers::from_transaction_id
                .eq(transaction_id)
                .or(transfers::to_transaction_id.eq(transaction_id)),
        )
        .first(conn)
        .optional()
        .map_err(|e| {
            tracing::error!(
                "Failed to find transfer by transaction id {}: {}",
                transaction_id,
                e
            );
            ApiError::from(e)
        })
}

/// Find a transfer by its primary key.
pub async fn find_transfer_by_id(pool: &DbPool, transfer_id: Uuid) -> Result<Transfer, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        transfers::table
            .find(transfer_id)
            .first(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to find transfer by id {}: {}", transfer_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Batch-fetch transfer metadata for a list of transaction IDs.
///
/// For each transaction ID that appears in the `transfers` table (as either
/// `from_transaction_id` or `to_transaction_id`), determines the "linked"
/// transaction, looks up that transaction's account, and returns the linked
/// account's name.
///
/// Returns a `HashMap` keyed by transaction_id → `TransferInfo`.
pub async fn find_transfer_info_for_transactions(
    pool: &DbPool,
    transaction_ids: &[Uuid],
) -> Result<HashMap<Uuid, TransferInfo>, ApiError> {
    if transaction_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let ids = transaction_ids.to_vec();
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        let mut result: HashMap<Uuid, TransferInfo> = HashMap::new();

        // Query 1: Find transfers where our transaction IDs appear as from_transaction_id.
        // The "linked" side is to_transaction_id → look up that transaction's account.
        let from_side_matches: Vec<(Uuid, Uuid, Uuid, String, BigDecimal)> = transfers::table
            .inner_join(transactions::table.on(transactions::id.eq(transfers::to_transaction_id)))
            .inner_join(accounts::table.on(accounts::id.eq(transactions::account_id)))
            .filter(transfers::from_transaction_id.eq_any(&ids))
            .select((
                transfers::id,
                transfers::from_transaction_id,
                transactions::account_id,
                accounts::name,
                transactions::amount, // the linked (counterpart) leg's amount
            ))
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to query from-side transfer info: {}", e);
                ApiError::from(e)
            })?;

        for (transfer_id, txn_id, linked_account_id, linked_account_name, linked_amount) in
            from_side_matches
        {
            result.insert(
                txn_id,
                TransferInfo {
                    transfer_id,
                    linked_account_id,
                    linked_account_name,
                    linked_amount: linked_amount.to_string(),
                },
            );
        }

        // Query 2: Find transfers where our transaction IDs appear as to_transaction_id.
        // The "linked" side is from_transaction_id → look up that transaction's account.
        let to_side_matches: Vec<(Uuid, Uuid, Uuid, String, BigDecimal)> = transfers::table
            .inner_join(transactions::table.on(transactions::id.eq(transfers::from_transaction_id)))
            .inner_join(accounts::table.on(accounts::id.eq(transactions::account_id)))
            .filter(transfers::to_transaction_id.eq_any(&ids))
            .select((
                transfers::id,
                transfers::to_transaction_id,
                transactions::account_id,
                accounts::name,
                transactions::amount, // the linked (counterpart) leg's amount
            ))
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to query to-side transfer info: {}", e);
                ApiError::from(e)
            })?;

        for (transfer_id, txn_id, linked_account_id, linked_account_name, linked_amount) in
            to_side_matches
        {
            result.insert(
                txn_id,
                TransferInfo {
                    transfer_id,
                    linked_account_id,
                    linked_account_name,
                    linked_amount: linked_amount.to_string(),
                },
            );
        }

        Ok(result)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Delete both transactions that form a transfer.
///
/// Deletes any transaction splits first, then deletes both transactions.
/// The `transfers` row is automatically removed via ON DELETE CASCADE on
/// the foreign keys.
pub async fn delete_transfer_and_transactions(
    pool: &DbPool,
    transfer: &Transfer,
) -> Result<(), ApiError> {
    let from_id = transfer.from_transaction_id;
    let to_id = transfer.to_transaction_id;

    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        conn.transaction(|conn| delete_transfer_ids_conn(conn, from_id, to_id))
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// [`delete_transfer_and_transactions`] on an existing connection, for use inside
/// `repositories::in_transaction` (which supplies the atomicity).
pub fn delete_transfer_and_transactions_conn(
    conn: &mut PgConnection,
    transfer: &Transfer,
) -> Result<(), ApiError> {
    delete_transfer_ids_conn(
        conn,
        transfer.from_transaction_id,
        transfer.to_transaction_id,
    )
}

fn delete_transfer_ids_conn(
    conn: &mut PgConnection,
    from_id: Uuid,
    to_id: Uuid,
) -> Result<(), ApiError> {
    let deleted = (|| -> Result<(), diesel::result::Error> {
        // 1. Delete any transaction splits for both transactions
        diesel::delete(
            transaction_splits::table
                .filter(transaction_splits::transaction_id.eq_any(&[from_id, to_id])),
        )
        .execute(conn)?;

        // 2. Delete both transactions (transfer row cascades automatically)
        diesel::delete(transactions::table.filter(transactions::id.eq_any(&[from_id, to_id])))
            .execute(conn)?;
        Ok(())
    })();
    deleted.map_err(|e| {
        tracing::error!(
            "Failed to delete transfer and transactions (from={}, to={}): {}",
            from_id,
            to_id,
            e
        );
        ApiError::from(e)
    })
}

/// Soft-delete both transactions that form a transfer.
///
/// Sets `is_deleted = true` and `deleted_at = now()` on both
/// `transfer.from_transaction_id` and `transfer.to_transaction_id`.
pub async fn soft_delete_transfer_transactions(
    pool: &DbPool,
    transfer: &Transfer,
) -> Result<(), ApiError> {
    let from_id = transfer.from_transaction_id;
    let to_id = transfer.to_transaction_id;

    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || soft_delete_transfer_ids_conn(&mut conn, from_id, to_id))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::Internal
        })?
}

/// [`soft_delete_transfer_transactions`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn soft_delete_transfer_transactions_conn(
    conn: &mut PgConnection,
    transfer: &Transfer,
) -> Result<(), ApiError> {
    soft_delete_transfer_ids_conn(
        conn,
        transfer.from_transaction_id,
        transfer.to_transaction_id,
    )
}

fn soft_delete_transfer_ids_conn(
    conn: &mut PgConnection,
    from_id: Uuid,
    to_id: Uuid,
) -> Result<(), ApiError> {
    let now = Utc::now();
    diesel::update(transactions::table.filter(transactions::id.eq_any(&[from_id, to_id])))
        .set((
            transactions::is_deleted.eq(true),
            transactions::deleted_at.eq(now),
        ))
        .execute(conn)
        .map_err(|e| {
            tracing::error!(
                "Failed to soft-delete transfer transactions (from={}, to={}): {}",
                from_id,
                to_id,
                e
            );
            ApiError::from(e)
        })
        .map(|_| ())
}

/// Restore both transactions that form a transfer.
///
/// Sets `is_deleted = false` and `deleted_at = None` on both
/// `transfer.from_transaction_id` and `transfer.to_transaction_id`.
pub async fn restore_transfer_transactions(
    pool: &DbPool,
    transfer: &Transfer,
) -> Result<(), ApiError> {
    let from_id = transfer.from_transaction_id;
    let to_id = transfer.to_transaction_id;

    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::update(transactions::table.filter(transactions::id.eq_any(&[from_id, to_id])))
            .set((
                transactions::is_deleted.eq(false),
                transactions::deleted_at.eq(None::<DateTime<Utc>>),
            ))
            .execute(&mut conn)
            .map_err(|e| {
                tracing::error!(
                    "Failed to restore transfer transactions (from={}, to={}): {}",
                    from_id,
                    to_id,
                    e
                );
                ApiError::from(e)
            })
            .map(|_| ())
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}
