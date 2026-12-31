use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use std::str::FromStr;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::{
        transaction::{
            DEFAULT_LIST_LIMIT, MAX_LIST_LIMIT, NewTransaction, Transaction, TransactionFilter,
            UpdateTransaction,
        },
        transaction_split::{NewTransactionSplit, TransactionSplit},
    },
    schema::{
        accounts, debt_transaction_metadata, payments, people, transaction_parts,
        transaction_splits, transactions, transfers,
    },
    types::CurrencyCode,
};

/// Apply the shared `TransactionFilter` WHERE clauses to a boxed `transactions`
/// query. Used by BOTH `list_transactions` and `count_transactions` so the two
/// cannot drift: any filter added here is inherited by both. Ordering, limit
/// and offset are intentionally NOT here (list applies them, count does not).
///
/// A macro rather than a function because the list query carries a joined
/// select tuple while the count query is a plain `transactions::table`, so the
/// two have different boxed types; a macro applies identical predicates to
/// whichever `$query` binding it is handed.
macro_rules! apply_transaction_filters {
    ($query:ident, $filters:expr) => {{
        // Soft-delete: default to active only.
        if $filters.is_deleted == Some(true) {
            $query = $query.filter(transactions::is_deleted.eq(true));
        } else {
            $query = $query.filter(transactions::is_deleted.eq(false));
        }
        if let Some(account_ids) = &$filters.account_id {
            $query = $query.filter(transactions::account_id.eq_any(account_ids.clone()));
        }
        if let Some(cat) = &$filters.category_id {
            // A divided transaction (#348) matches when any of its parts does. It has no
            // category of its own, so on its own that must not make it uncategorised.
            let divided = transaction_parts::table.select(transaction_parts::transaction_id);
            let in_category = transactions::category_id
                .is_not_null()
                .and(
                    transactions::category_id
                        .assume_not_null()
                        .eq_any(cat.ids.clone()),
                )
                .or(transactions::id.eq_any(
                    divided.filter(
                        transaction_parts::category_id.is_not_null().and(
                            transaction_parts::category_id
                                .assume_not_null()
                                .eq_any(cat.ids.clone()),
                        ),
                    ),
                ));
            // Nor does a payment need one (#364).
            let uncategorised = transactions::category_id
                .is_null()
                .and(transactions::id.ne_all(divided))
                .and(transactions::id.ne_all(payments::table.select(payments::transaction_id)))
                .or(transactions::id
                    .eq_any(divided.filter(transaction_parts::category_id.is_null())));
            match (cat.ids.is_empty(), cat.uncategorised) {
                (false, true) => $query = $query.filter(in_category.or(uncategorised)),
                (false, false) => $query = $query.filter(in_category),
                (true, true) => $query = $query.filter(uncategorised),
                (true, false) => {}
            }
        }
        // Paid by others: a debt_transaction_metadata row exists for the transaction.
        // A SQL fragment rather than a Diesel subquery: the list query already
        // LEFT JOINs debt_transaction_metadata, and Diesel rejects the same table
        // appearing twice. The fragment has no user input.
        if let Some(paid) = $filters.paid_by_others {
            let exists = "EXISTS (SELECT 1 FROM debt_transaction_metadata dtm_f \
                          WHERE dtm_f.transaction_id = transactions.id)";
            let clause = match paid {
                crate::models::transaction::PaidByOthers::Only => exists.to_string(),
                crate::models::transaction::PaidByOthers::Exclude => format!("NOT {}", exists),
            };
            $query = $query.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(&clause));
        }
        if let Some(person_id) = $filters.person_id {
            let split_txn_ids = transaction_splits::table
                .filter(transaction_splits::person_id.eq(person_id))
                .select(transaction_splits::transaction_id);
            $query = $query.filter(transactions::id.eq_any(split_txn_ids));
        }
        if let Some(start_date) = $filters.start_date {
            $query = $query.filter(transactions::date.ge(start_date));
        }
        if let Some(end_date) = $filters.end_date {
            $query = $query.filter(transactions::date.le(end_date));
        }
        if let Some(min_amount) = $filters.min_amount {
            let min_bd = BigDecimal::from_str(&min_amount.to_string()).map_err(|e| {
                tracing::error!("Failed to convert min_amount to BigDecimal: {}", e);
                ApiError::Validation("Invalid min_amount".to_string())
            })?;
            $query = $query.filter(transactions::amount.ge(min_bd));
        }
        if let Some(max_amount) = $filters.max_amount {
            let max_bd = BigDecimal::from_str(&max_amount.to_string()).map_err(|e| {
                tracing::error!("Failed to convert max_amount to BigDecimal: {}", e);
                ApiError::Validation("Invalid max_amount".to_string())
            })?;
            $query = $query.filter(transactions::amount.le(max_bd));
        }
        if let Some(search) = &$filters.search {
            let search_pattern = format!("%{}%", search);
            $query = $query.filter(
                transactions::title
                    .ilike(search_pattern.clone())
                    .or(transactions::notes.ilike(search_pattern)),
            );
        }
        // Exclude a specific id (e.g. the row a counterpart is being found for).
        if let Some(exclude_id) = $filters.exclude_id {
            $query = $query.filter(transactions::id.ne(exclude_id));
        }
        // Transfer membership via the transfers table (either leg).
        if let Some(in_transfer) = $filters.in_transfer {
            let in_transfer_ids = transfers::table
                .select(transfers::from_transaction_id)
                .union(transfers::table.select(transfers::to_transaction_id));
            if in_transfer {
                $query = $query.filter(transactions::id.eq_any(in_transfer_ids));
            } else {
                $query = $query.filter(transactions::id.ne_all(in_transfer_ids));
            }
        }
        // Split presence: a single set-membership test, not a per-row lookup.
        if let Some(has_splits) = $filters.has_splits {
            let split_txn_ids =
                transaction_splits::table.select(transaction_splits::transaction_id);
            if has_splits {
                $query = $query.filter(transactions::id.eq_any(split_txn_ids));
            } else {
                $query = $query.filter(transactions::id.ne_all(split_txn_ids));
            }
        }
        if let Some(has_parts) = $filters.has_parts {
            let divided = transaction_parts::table.select(transaction_parts::transaction_id);
            if has_parts {
                $query = $query.filter(transactions::id.eq_any(divided));
            } else {
                $query = $query.filter(transactions::id.ne_all(divided));
            }
        }
        // Amount sign.
        match $filters.sign {
            Some(crate::models::transaction::AmountSign::Positive) => {
                $query = $query.filter(transactions::amount.gt(BigDecimal::from(0)))
            }
            Some(crate::models::transaction::AmountSign::Negative) => {
                $query = $query.filter(transactions::amount.lt(BigDecimal::from(0)))
            }
            None => {}
        }
    }};
}

/// A transaction row joined with optional debt metadata (payer info + expense details).
/// The fields are in the order the queries select them.
#[derive(Queryable)]
pub struct TransactionWithDebtInfo {
    pub transaction: Transaction,
    pub payer_person_id: Option<Uuid>,
    pub payer_person_name: Option<String>,
    pub total_cost: Option<bigdecimal::BigDecimal>,
    pub expense_participants: Option<serde_json::Value>,
    /// The account's currency, which is the transaction's.
    pub currency: CurrencyCode,
}

/// Create a new transaction
pub async fn create_transaction(
    pool: &DbPool,
    user_id: Uuid,
    new_transaction: NewTransaction,
) -> Result<Transaction, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::insert_into(transactions::table)
            .values(&new_transaction)
            .get_result(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to create transaction for user {}: {}", user_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Bulk create multiple transactions in a single INSERT statement.
///
/// Uses Diesel's multi-row insert (`INSERT INTO ... VALUES (...), (...), ...`)
/// which is atomic — all rows succeed or none do.
///
/// # Arguments
///
/// * `pool` - Database connection pool
/// * `new_transactions` - Vector of transactions to insert
///
/// # Returns
///
/// Returns all created `Transaction` rows on success.
///
/// # Errors
///
/// Returns `ApiError` if the insert fails (e.g. constraint violation).
/// The entire batch is rolled back on any failure.
pub async fn bulk_create_transactions(
    pool: &DbPool,
    new_transactions: Vec<NewTransaction>,
) -> Result<Vec<Transaction>, ApiError> {
    if new_transactions.is_empty() {
        return Ok(Vec::new());
    }

    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    let count = new_transactions.len();

    tokio::task::spawn_blocking(move || {
        diesel::insert_into(transactions::table)
            .values(&new_transactions)
            .get_results(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to bulk create {} transactions: {}", count, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Find transaction by ID with optional debt metadata via LEFT JOIN.
/// Find an ACTIVE (not soft-deleted) transaction by id.
///
/// This is the fail-safe default: it excludes soft-deleted rows, so mutating
/// paths (update, convert-to-transfer, debt-update) and any future by-id caller
/// cannot accidentally operate on a deleted transaction. Callers that
/// legitimately need deleted rows (detail view, delete, restore,
/// permanent-delete, trash) must use [`find_by_id_including_deleted`] explicitly.
pub async fn find_by_id(
    pool: &DbPool,
    transaction_id: Uuid,
) -> Result<TransactionWithDebtInfo, ApiError> {
    find_by_id_inner(pool, transaction_id, false).await
}

/// Find a transaction by id, INCLUDING soft-deleted rows.
///
/// Only for paths that must see deleted transactions: the detail view (renders
/// a "deleted" banner rather than 404ing), delete/restore, permanent-delete,
/// and the trash listing. Prefer [`find_by_id`] everywhere else.
pub async fn find_by_id_including_deleted(
    pool: &DbPool,
    transaction_id: Uuid,
) -> Result<TransactionWithDebtInfo, ApiError> {
    find_by_id_inner(pool, transaction_id, true).await
}

/// Refuse a transaction that doesn't exist or belongs to another user, with the same
/// error for both. A trashed transaction still counts as the user's.
pub fn ensure_owned(pool: &DbPool, transaction_id: Uuid, user_id: Uuid) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    transactions::table
        .find(transaction_id)
        .filter(transactions::user_id.eq(user_id))
        .select(transactions::id)
        .first::<Uuid>(&mut conn)?;

    Ok(())
}

async fn find_by_id_inner(
    pool: &DbPool,
    transaction_id: Uuid,
    include_deleted: bool,
) -> Result<TransactionWithDebtInfo, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        let mut query = transactions::table
            .inner_join(accounts::table.on(accounts::id.eq(transactions::account_id)))
            .left_join(
                debt_transaction_metadata::table
                    .on(debt_transaction_metadata::transaction_id.eq(transactions::id)),
            )
            .left_join(
                people::table.on(people::id
                    .nullable()
                    .eq(debt_transaction_metadata::payer_person_id.nullable())),
            )
            .filter(transactions::id.eq(transaction_id))
            .into_boxed();

        // Fail-safe default: exclude soft-deleted rows unless explicitly requested.
        if !include_deleted {
            query = query.filter(transactions::is_deleted.eq(false));
        }

        query
            .select((
                transactions::all_columns,
                debt_transaction_metadata::payer_person_id.nullable(),
                people::name.nullable(),
                debt_transaction_metadata::total_cost.nullable(),
                debt_transaction_metadata::expense_participants.nullable(),
                accounts::currency,
            ))
            .first(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to find transaction by id {}: {}", transaction_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// List transactions for a user with optional filters, including debt metadata via LEFT JOIN.
pub async fn list_transactions(
    pool: &DbPool,
    user_id: Uuid,
    filters: TransactionFilter,
) -> Result<Vec<TransactionWithDebtInfo>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        let mut query = transactions::table
            .inner_join(accounts::table.on(accounts::id.eq(transactions::account_id)))
            .left_join(
                debt_transaction_metadata::table
                    .on(debt_transaction_metadata::transaction_id.eq(transactions::id)),
            )
            .left_join(
                people::table.on(people::id
                    .nullable()
                    .eq(debt_transaction_metadata::payer_person_id.nullable())),
            )
            .filter(transactions::user_id.eq(user_id))
            .select((
                transactions::all_columns,
                debt_transaction_metadata::payer_person_id.nullable(),
                people::name.nullable(),
                debt_transaction_metadata::total_cost.nullable(),
                debt_transaction_metadata::expense_participants.nullable(),
                accounts::currency,
            ))
            .into_boxed();

        // Shared WHERE clauses (see apply_transaction_filters). Kept in step
        // with count_transactions via the same macro.
        apply_transaction_filters!(query, filters);

        // Apply ordering. When a reference amount is given, order by closeness of
        // the absolute amount to it IN SQL, so the ORDER BY runs before the
        // LIMIT and the cap keeps the closest matches rather than the most
        // recent ones (this is what lets the convert candidate search avoid
        // issue #87 on this path). Otherwise fall back to newest-first.
        if let Some(closest_to) = filters.closest_to {
            query = query.order(
                diesel::dsl::sql::<diesel::sql_types::Double>(&format!(
                    "ABS(ABS(transactions.amount) - {})",
                    closest_to
                ))
                .asc(),
            );
        } else {
            query = query.order(transactions::date.desc());
        }
        // Tie-break on id so pages are stable: rows that share a date (or an
        // amount gap) keep one order across requests, so walking the pages with
        // offset neither skips nor repeats a row.
        query = query.then_order_by(transactions::id.desc());

        // Pagination. The limit is honoured exactly; one outside 1..=MAX is
        // refused rather than quietly shortened (#87: a `.min(100)` here used to
        // hand a caller that asked for 1000 only the 100 newest rows).
        let limit = filters.limit.unwrap_or(DEFAULT_LIST_LIMIT);
        if !(1..=MAX_LIST_LIMIT).contains(&limit) {
            return Err(ApiError::Validation(format!(
                "Limit must be between 1 and {}",
                MAX_LIST_LIMIT
            )));
        }
        let offset = filters.offset.unwrap_or(0);

        query
            .limit(limit)
            .offset(offset)
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to list transactions for user {}: {}", user_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Count transactions matching the same filters as [`list_transactions`],
/// ignoring pagination and ordering. Used to report an HONEST total (e.g.
/// "showing 5 of 12") that is NOT subject to the page limit, so the "12" is
/// the real number of matches. The WHERE clauses below MUST stay in step
/// with `list_transactions`; only limit/offset/order are intentionally omitted.
pub async fn count_transactions(
    pool: &DbPool,
    user_id: Uuid,
    filters: TransactionFilter,
) -> Result<i64, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        let mut query = transactions::table
            .filter(transactions::user_id.eq(user_id))
            .into_boxed();

        // Same WHERE clauses as list_transactions, via the shared macro, so the
        // count cannot drift from what the list would return.
        apply_transaction_filters!(query, filters);

        query.count().get_result(&mut conn).map_err(|e| {
            tracing::error!("Failed to count transactions for user {}: {}", user_id, e);
            ApiError::from(e)
        })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Update transaction
pub async fn update_transaction(
    pool: &DbPool,
    transaction_id: Uuid,
    updates: UpdateTransaction,
) -> Result<Transaction, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        // Apply updates one at a time
        if let Some(account_id) = updates.account_id {
            diesel::update(transactions::table.find(transaction_id))
                .set(transactions::account_id.eq(account_id))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!(
                        "Failed to update transaction account_id {}: {}",
                        transaction_id,
                        e
                    );
                    ApiError::from(e)
                })?;
        }
        if let Some(category_id) = updates.category_id {
            diesel::update(transactions::table.find(transaction_id))
                .set(transactions::category_id.eq(category_id))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!(
                        "Failed to update transaction category_id {}: {}",
                        transaction_id,
                        e
                    );
                    ApiError::from(e)
                })?;
        }
        if let Some(title) = updates.title {
            diesel::update(transactions::table.find(transaction_id))
                .set(transactions::title.eq(title))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!(
                        "Failed to update transaction title {}: {}",
                        transaction_id,
                        e
                    );
                    ApiError::from(e)
                })?;
        }
        if let Some(amount) = updates.amount {
            diesel::update(transactions::table.find(transaction_id))
                .set(transactions::amount.eq(amount))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!(
                        "Failed to update transaction amount {}: {}",
                        transaction_id,
                        e
                    );
                    ApiError::from(e)
                })?;
        }
        if let Some(date) = updates.date {
            diesel::update(transactions::table.find(transaction_id))
                .set(transactions::date.eq(date))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!(
                        "Failed to update transaction date {}: {}",
                        transaction_id,
                        e
                    );
                    ApiError::from(e)
                })?;
        }
        if let Some(notes) = updates.notes {
            diesel::update(transactions::table.find(transaction_id))
                .set(transactions::notes.eq(notes))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!(
                        "Failed to update transaction notes {}: {}",
                        transaction_id,
                        e
                    );
                    ApiError::from(e)
                })?;
        }
        // The split group label. Unlike most fields above, this is a double-Option:
        // the outer `Some` means "the caller said something", and the inner value is
        // what they said, so `Some(None)` CLEARS the column. `category_id` works the
        // same way; the other fields cannot be set to NULL, because a JSON `null`
        // collapses into `None` and becomes a no-op.
        if let Some(split_group_id) = updates.split_group_id {
            diesel::update(transactions::table.find(transaction_id))
                .set(transactions::split_group_id.eq(split_group_id))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!(
                        "Failed to update transaction split group {}: {}",
                        transaction_id,
                        e
                    );
                    ApiError::from(e)
                })?;
        }

        // Return the updated transaction
        transactions::table
            .find(transaction_id)
            .first(&mut conn)
            .map_err(|e| {
                tracing::error!(
                    "Failed to fetch updated transaction {}: {}",
                    transaction_id,
                    e
                );
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Hard-delete a transaction permanently from the database.
///
/// This performs an actual `DELETE FROM transactions WHERE id = transaction_id`.
/// Use `soft_delete_transaction()` for the default soft-delete behaviour.
pub async fn hard_delete_transaction(pool: &DbPool, transaction_id: Uuid) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || hard_delete_transaction_conn(&mut conn, transaction_id))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::Internal
        })?
}

/// Create a transaction split
pub async fn create_split(
    pool: &DbPool,
    transaction_id: Uuid,
    split: NewTransactionSplit,
) -> Result<TransactionSplit, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::insert_into(transaction_splits::table)
            .values(&split)
            .get_result(&mut conn)
            .map_err(|e| {
                tracing::error!(
                    "Failed to create split for transaction {}: {}",
                    transaction_id,
                    e
                );
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Get all splits for a transaction
pub async fn list_splits_for_transaction(
    pool: &DbPool,
    transaction_id: Uuid,
) -> Result<Vec<TransactionSplit>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        transaction_splits::table
            .filter(transaction_splits::transaction_id.eq(transaction_id))
            .order(transaction_splits::created_at.asc())
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!(
                    "Failed to get splits for transaction {}: {}",
                    transaction_id,
                    e
                );
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Delete all splits for a transaction
pub async fn delete_splits_for_transaction(
    pool: &DbPool,
    transaction_id: Uuid,
) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        delete_splits_for_transaction_conn(&mut conn, transaction_id)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Update a split's amount by split ID (preserves split ID for sync records)
pub async fn update_split_amount(
    pool: &DbPool,
    split_id: Uuid,
    new_amount: BigDecimal,
) -> Result<TransactionSplit, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::update(transaction_splits::table.find(split_id))
            .set(transaction_splits::amount.eq(new_amount))
            .get_result(&mut conn)
            .map_err(|e| {
                tracing::error!(
                    "Failed to update split amount for split {}: {}",
                    split_id,
                    e
                );
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Soft-delete a transaction by setting `is_deleted = true` and `deleted_at = now()`.
///
/// Returns the updated `Transaction`.
pub async fn soft_delete_transaction(
    pool: &DbPool,
    transaction_id: Uuid,
) -> Result<Transaction, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || soft_delete_transaction_conn(&mut conn, transaction_id))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::Internal
        })?
}

/// Restore a soft-deleted transaction by setting `is_deleted = false` and `deleted_at = None`.
///
/// Returns the updated `Transaction`.
pub async fn restore_transaction(
    pool: &DbPool,
    transaction_id: Uuid,
) -> Result<Transaction, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::update(transactions::table.find(transaction_id))
            .set((
                transactions::is_deleted.eq(false),
                transactions::deleted_at.eq(None::<DateTime<Utc>>),
            ))
            .get_result(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to restore transaction {}: {}", transaction_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Find all soft-deleted transactions whose `deleted_at` is older than the given cutoff.
///
/// These are candidates for permanent purging by the background worker.
pub async fn find_expired_soft_deleted(
    pool: &DbPool,
    cutoff: DateTime<Utc>,
) -> Result<Vec<Transaction>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        transactions::table
            .filter(transactions::is_deleted.eq(true))
            .filter(transactions::deleted_at.lt(cutoff))
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to find expired soft-deleted transactions: {}", e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Delete a single split by its ID
pub async fn delete_split_by_id(pool: &DbPool, split_id: Uuid) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::delete(transaction_splits::table.find(split_id))
            .execute(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to delete split {}: {}", split_id, e);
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

/// Outcome of [`bulk_soft_delete`]: rows deleted, per-id failures, and the
/// (transaction_id, split_id) pairs whose external split sync must be notified.
#[derive(Debug, Default)]
pub struct BulkSoftDeleteOutcome {
    pub deleted_ids: Vec<Uuid>,
    pub failed: Vec<(Uuid, String)>,
    pub splits: Vec<(Uuid, Uuid)>,
}

/// Soft-delete many transactions in ONE database transaction. Ids the user does
/// not own (or that do not exist) and already-deleted rows are reported as
/// failures; a transfer leg always takes its partner leg with it.
pub async fn bulk_soft_delete(
    pool: &DbPool,
    user_id: Uuid,
    ids: Vec<Uuid>,
) -> Result<BulkSoftDeleteOutcome, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        conn.transaction::<_, diesel::result::Error, _>(|conn| {
            use std::collections::{HashMap, HashSet};

            let rows: HashMap<Uuid, (Uuid, bool)> = transactions::table
                .filter(transactions::id.eq_any(&ids))
                .select((
                    transactions::id,
                    transactions::user_id,
                    transactions::is_deleted,
                ))
                .load::<(Uuid, Uuid, bool)>(conn)?
                .into_iter()
                .map(|(id, owner, deleted)| (id, (owner, deleted)))
                .collect();

            let legs: Vec<(Uuid, Uuid)> = transfers::table
                .filter(
                    transfers::from_transaction_id
                        .eq_any(&ids)
                        .or(transfers::to_transaction_id.eq_any(&ids)),
                )
                .select((transfers::from_transaction_id, transfers::to_transaction_id))
                .load(conn)?;
            let mut partner: HashMap<Uuid, Uuid> = HashMap::new();
            for (from, to) in legs {
                partner.insert(from, to);
                partner.insert(to, from);
            }

            let mut outcome = BulkSoftDeleteOutcome::default();
            let mut to_delete: Vec<Uuid> = Vec::new();
            let mut marked: HashSet<Uuid> = HashSet::new();
            let mut seen: HashSet<Uuid> = HashSet::new();

            for id in ids.iter().copied() {
                if !seen.insert(id) || marked.contains(&id) {
                    continue; // duplicate, or already taken as a transfer partner
                }
                match rows.get(&id) {
                    Some((owner, _)) if *owner != user_id => outcome
                        .failed
                        .push((id, "Transaction not found".to_string())),
                    None => outcome
                        .failed
                        .push((id, "Transaction not found".to_string())),
                    Some((_, true)) => outcome
                        .failed
                        .push((id, "Transaction is already deleted".to_string())),
                    Some((_, false)) => {
                        marked.insert(id);
                        to_delete.push(id);
                        if let Some(other) = partner.get(&id)
                            && marked.insert(*other)
                        {
                            to_delete.push(*other);
                        }
                    }
                }
            }

            if !to_delete.is_empty() {
                let now = Utc::now();
                outcome.deleted_ids = diesel::update(
                    transactions::table
                        .filter(transactions::id.eq_any(&to_delete))
                        .filter(transactions::user_id.eq(user_id))
                        .filter(transactions::is_deleted.eq(false)),
                )
                .set((
                    transactions::is_deleted.eq(true),
                    transactions::deleted_at.eq(now),
                ))
                .returning(transactions::id)
                .get_results(conn)?;

                outcome.splits = transaction_splits::table
                    .filter(transaction_splits::transaction_id.eq_any(&outcome.deleted_ids))
                    .select((transaction_splits::transaction_id, transaction_splits::id))
                    .load(conn)?;
            }

            Ok(outcome)
        })
        .map_err(|e| {
            tracing::error!("Bulk soft delete failed for user {}: {}", user_id, e);
            ApiError::from(e)
        })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

// ---------------------------------------------------------------------------
// Connection-scoped variants, for composing several writes in ONE transaction.
//
// Each takes `&mut PgConnection` instead of the pool, so a caller inside
// `repositories::in_transaction` can sequence them atomically. The async functions
// above delegate to these, so every query has exactly one implementation.
// ---------------------------------------------------------------------------

/// Apply the present fields of `updates` and return the resulting row.
pub fn update_transaction_conn(
    conn: &mut PgConnection,
    transaction_id: Uuid,
    updates: crate::models::UpdateTransaction,
) -> Result<Transaction, ApiError> {
    if let Some(account_id) = updates.account_id {
        diesel::update(transactions::table.find(transaction_id))
            .set(transactions::account_id.eq(account_id))
            .execute(conn)?;
    }
    // Double-Option, like `split_group_id` below: Some(None) removes the category.
    if let Some(category_id) = updates.category_id {
        diesel::update(transactions::table.find(transaction_id))
            .set(transactions::category_id.eq(category_id))
            .execute(conn)?;
    }
    if let Some(title) = updates.title {
        diesel::update(transactions::table.find(transaction_id))
            .set(transactions::title.eq(title))
            .execute(conn)?;
    }
    if let Some(amount) = updates.amount {
        diesel::update(transactions::table.find(transaction_id))
            .set(transactions::amount.eq(amount))
            .execute(conn)?;
    }
    if let Some(date) = updates.date {
        diesel::update(transactions::table.find(transaction_id))
            .set(transactions::date.eq(date))
            .execute(conn)?;
    }
    if let Some(notes) = updates.notes {
        diesel::update(transactions::table.find(transaction_id))
            .set(transactions::notes.eq(notes))
            .execute(conn)?;
    }
    // Double-Option: the outer Some means the caller spoke, the inner value is what
    // they said, so Some(None) clears the column.
    if let Some(split_group_id) = updates.split_group_id {
        diesel::update(transactions::table.find(transaction_id))
            .set(transactions::split_group_id.eq(split_group_id))
            .execute(conn)?;
    }

    Ok(transactions::table.find(transaction_id).first(conn)?)
}

pub fn list_splits_for_transaction_conn(
    conn: &mut PgConnection,
    transaction_id: Uuid,
) -> Result<Vec<crate::models::TransactionSplit>, ApiError> {
    use crate::schema::transaction_splits;
    Ok(transaction_splits::table
        .filter(transaction_splits::transaction_id.eq(transaction_id))
        .load::<crate::models::TransactionSplit>(conn)?)
}

pub fn update_split_amount_conn(
    conn: &mut PgConnection,
    split_id: Uuid,
    amount: BigDecimal,
) -> Result<crate::models::TransactionSplit, ApiError> {
    use crate::schema::transaction_splits;
    Ok(diesel::update(transaction_splits::table.find(split_id))
        .set(transaction_splits::amount.eq(amount))
        .get_result(conn)?)
}

pub fn create_split_conn(
    conn: &mut PgConnection,
    new_split: crate::models::NewTransactionSplit,
) -> Result<crate::models::TransactionSplit, ApiError> {
    use crate::schema::transaction_splits;
    Ok(diesel::insert_into(transaction_splits::table)
        .values(&new_split)
        .get_result(conn)?)
}

pub fn soft_delete_transaction_conn(
    conn: &mut PgConnection,
    transaction_id: Uuid,
) -> Result<Transaction, ApiError> {
    let now = Utc::now();
    diesel::update(transactions::table.find(transaction_id))
        .set((
            transactions::is_deleted.eq(true),
            transactions::deleted_at.eq(now),
        ))
        .get_result(conn)
        .map_err(|e| {
            tracing::error!(
                "Failed to soft-delete transaction {}: {}",
                transaction_id,
                e
            );
            ApiError::from(e)
        })
}

pub fn delete_splits_for_transaction_conn(
    conn: &mut PgConnection,
    transaction_id: Uuid,
) -> Result<(), ApiError> {
    use crate::schema::transaction_splits;
    diesel::delete(
        transaction_splits::table.filter(transaction_splits::transaction_id.eq(transaction_id)),
    )
    .execute(conn)
    .map_err(|e| {
        tracing::error!(
            "Failed to delete splits for transaction {}: {}",
            transaction_id,
            e
        );
        ApiError::from(e)
    })
    .map(|_| ())
}

pub fn hard_delete_transaction_conn(
    conn: &mut PgConnection,
    transaction_id: Uuid,
) -> Result<(), ApiError> {
    diesel::delete(transactions::table.find(transaction_id))
        .execute(conn)
        .map_err(|e| {
            tracing::error!("Failed to delete transaction {}: {}", transaction_id, e);
            ApiError::from(e)
        })
        .map(|_| ())
}

pub fn delete_split_by_id_conn(conn: &mut PgConnection, split_id: Uuid) -> Result<(), ApiError> {
    use crate::schema::transaction_splits;
    diesel::delete(transaction_splits::table.find(split_id)).execute(conn)?;
    Ok(())
}

/// The transaction a user's earlier create with this idempotency key produced (#124).
pub async fn find_idempotent_transaction_id(
    pool: &DbPool,
    user_id: Uuid,
    key: String,
) -> Result<Option<Uuid>, ApiError> {
    use crate::schema::transaction_idempotency_keys as tik;
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;
    tokio::task::spawn_blocking(move || {
        tik::table
            .filter(tik::user_id.eq(user_id))
            .filter(tik::idempotency_key.eq(key))
            .select(tik::transaction_id)
            .first::<Uuid>(&mut conn)
            .optional()
            .map_err(ApiError::from)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
}

/// Claim an idempotency key for a transaction inside the create's own DB transaction.
///
/// Returns `false` when the key is already taken. `ON CONFLICT DO NOTHING` waits for a
/// concurrent create holding the same key to commit or roll back, so two in-flight
/// requests with one key can never both write.
pub fn claim_idempotency_key_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    key: &str,
    transaction_id: Uuid,
) -> Result<bool, ApiError> {
    use crate::schema::transaction_idempotency_keys as tik;
    let inserted = diesel::insert_into(tik::table)
        .values((
            tik::user_id.eq(user_id),
            tik::idempotency_key.eq(key),
            tik::transaction_id.eq(transaction_id),
        ))
        .on_conflict_do_nothing()
        .execute(conn)?;
    Ok(inserted == 1)
}

/// Insert a transaction row on an existing connection, for composing with its split
/// rows inside one transaction.
pub fn create_transaction_conn(
    conn: &mut PgConnection,
    new_transaction: crate::models::NewTransaction,
) -> Result<Transaction, ApiError> {
    Ok(diesel::insert_into(transactions::table)
        .values(&new_transaction)
        .get_result::<Transaction>(conn)?)
}

/// Which of `transaction_ids` are split with at least one person who is linked to a split
/// provider, in the given order. There is nothing to sync for the others.
pub async fn split_with_linked_people(
    pool: &DbPool,
    transaction_ids: Vec<Uuid>,
) -> Result<Vec<Uuid>, ApiError> {
    use crate::schema::{person_split_configs, transaction_splits};
    if transaction_ids.is_empty() {
        return Ok(transaction_ids);
    }
    super::in_transaction(pool, "find splits to sync", move |conn| {
        let linked: std::collections::HashSet<Uuid> = transaction_splits::table
            .inner_join(
                person_split_configs::table
                    .on(person_split_configs::person_id.eq(transaction_splits::person_id)),
            )
            .filter(transaction_splits::transaction_id.eq_any(&transaction_ids))
            .select(transaction_splits::transaction_id)
            .load::<Uuid>(conn)?
            .into_iter()
            .collect();
        Ok(transaction_ids
            .into_iter()
            .filter(|id| linked.contains(id))
            .collect())
    })
    .await
}
