use bigdecimal::BigDecimal;
use chrono::{DateTime, NaiveDate, Utc};
use diesel::prelude::*;
use diesel::sql_types::{Array, Nullable, Numeric, Timestamptz, Uuid as DieselUuid};
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::{
        budget::{Budget, NewBudget, UpdateBudget},
        budget_range::{BudgetRange, NewBudgetRange},
    },
    repositories::{
        payment::NOT_A_PAYMENT,
        transaction_part::{CATEGORY, PARTS_OF_T},
    },
    schema::{budget_ranges, budgets},
    types::CurrencyCode,
};

/// Result of budget spending aggregation grouped by currency.
/// Used by `calculate_spending_by_currency` to return split-adjusted
/// spending totals that the service layer converts to the primary currency.
#[derive(Debug, QueryableByName)]
pub struct CurrencySpending {
    #[diesel(sql_type = crate::schema::sql_types::CurrencyCode)]
    pub currency: CurrencyCode,
    #[diesel(sql_type = Numeric)]
    pub total_user_spending: BigDecimal,
}

/// Create a new budget
pub async fn create_budget(
    pool: &DbPool,
    user_id: Uuid,
    new_budget: NewBudget,
) -> Result<Budget, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::insert_into(budgets::table)
            .values(&new_budget)
            .get_result(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to create budget for user {}: {}", user_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Find budget by ID
pub async fn find_by_id(pool: &DbPool, budget_id: Uuid) -> Result<Budget, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        budgets::table
            .find(budget_id)
            .first(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to find budget by id {}: {}", budget_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// List all budgets for a user
pub async fn list_by_user(pool: &DbPool, user_id: Uuid) -> Result<Vec<Budget>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        budgets::table
            .filter(budgets::user_id.eq(user_id))
            .order(budgets::created_at.desc())
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to list budgets for user {}: {}", user_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Update budget
pub async fn update_budget(
    pool: &DbPool,
    budget_id: Uuid,
    updates: UpdateBudget,
) -> Result<Budget, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        // Apply updates one at a time
        if let Some(name) = updates.name {
            diesel::update(budgets::table.find(budget_id))
                .set(budgets::name.eq(name))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!("Failed to update budget name {}: {}", budget_id, e);
                    ApiError::from(e)
                })?;
        }
        if let Some(filters) = updates.filters {
            diesel::update(budgets::table.find(budget_id))
                .set(budgets::filters.eq(filters))
                .execute(&mut conn)
                .map_err(|e| {
                    tracing::error!("Failed to update budget filters {}: {}", budget_id, e);
                    ApiError::from(e)
                })?;
        }

        // Return the updated budget
        budgets::table
            .find(budget_id)
            .first(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to fetch updated budget {}: {}", budget_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Delete budget
pub async fn delete_budget(pool: &DbPool, budget_id: Uuid) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::delete(budgets::table.find(budget_id))
            .execute(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to delete budget {}: {}", budget_id, e);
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

/// Create a budget range
pub async fn create_range(
    pool: &DbPool,
    budget_id: Uuid,
    range: NewBudgetRange,
) -> Result<BudgetRange, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::insert_into(budget_ranges::table)
            .values(&range)
            .get_result(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to create range for budget {}: {}", budget_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Get active budget range for a specific date
pub async fn get_active_range(
    pool: &DbPool,
    budget_id: Uuid,
    date: NaiveDate,
) -> Result<Option<BudgetRange>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        budget_ranges::table
            .filter(budget_ranges::budget_id.eq(budget_id))
            .filter(budget_ranges::start_date.le(date))
            // If end_date is NULL, the budget is active indefinitely
            // If end_date is set, it must be >= date
            .filter(
                budget_ranges::end_date
                    .is_null()
                    .or(budget_ranges::end_date.ge(date)),
            )
            // Deterministic: the latest start_date covering the date wins
            // (ties broken by the most recently created range).
            .order((
                budget_ranges::start_date.desc(),
                budget_ranges::created_at.desc(),
            ))
            .first(&mut conn)
            .optional()
            .map_err(|e| {
                tracing::error!(
                    "Failed to get active range for budget {} on date {}: {}",
                    budget_id,
                    date,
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

/// List all ranges for a budget
pub async fn list_ranges_for_budget(
    pool: &DbPool,
    budget_id: Uuid,
) -> Result<Vec<BudgetRange>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        budget_ranges::table
            .filter(budget_ranges::budget_id.eq(budget_id))
            .order((
                budget_ranges::start_date.desc(),
                budget_ranges::created_at.desc(),
            ))
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to list ranges for budget {}: {}", budget_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Calculate budget spending grouped by currency, accounting for transaction splits.
///
/// Executes a single SQL query that:
/// 1. JOINs transactions with accounts (to get currency)
/// 2. Uses a correlated subquery on transaction_splits to compute positive split totals
/// 3. Computes user's share: ABS(amount) - COALESCE(positive_splits, 0)
/// 4. Groups by currency and sums the user's shares
///
/// A transaction divided between categories counts part by part, each under its own
/// category and with its proportion of the splits taken off (#348).
///
/// Only positive splits (regular splits where friends owe the user) are subtracted.
/// The split of a debt transaction is ignored, whoever owes whom — the transaction amount
/// already represents the user's share.
///
/// A payment to somebody is not spending, whatever its category (#364).
///
/// `category_ids` and `account_ids` each narrow the sum to those ids; an empty
/// list does not narrow it.
pub async fn calculate_spending_by_currency(
    pool: &DbPool,
    user_id: Uuid,
    category_ids: Vec<Uuid>,
    account_ids: Vec<Uuid>,
    start_date: Option<DateTime<Utc>>,
    end_date: Option<DateTime<Utc>>,
    exclude_category_ids: Vec<Uuid>,
) -> Result<Vec<CurrencySpending>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        // Categories excluded from analysis are dropped only for overall
        // (no-category) budgets: a budget explicitly scoped to a category is
        // honoured even if that category is excluded elsewhere. The clause
        // never affects NULL-category (uncategorised) transactions.
        diesel::sql_query(format!(
            "SELECT \
                a.currency, \
                SUM( \
                    COALESCE( \
                        p.user_share, \
                        ABS(t.amount) - COALESCE( \
                            (SELECT SUM(ts.amount) \
                             FROM transaction_splits ts \
                             WHERE ts.transaction_id = t.id AND ts.amount > 0 \
                               AND a.type <> 'DEBT'), \
                            0 \
                        ) \
                    ) \
                ) AS total_user_spending \
            FROM transactions t \
            JOIN accounts a ON a.id = t.account_id \
            LEFT JOIN LATERAL ({PARTS_OF_T}) p ON true \
            WHERE t.user_id = $1 \
              AND t.amount < 0 \
              AND t.is_deleted = false \
              AND {NOT_A_PAYMENT} \
              AND (cardinality($2) = 0 OR {CATEGORY} = ANY($2)) \
              AND ($3::timestamptz IS NULL OR t.date >= $3) \
              AND ($4::timestamptz IS NULL OR t.date <= $4) \
              AND (cardinality($5) = 0 OR t.account_id = ANY($5)) \
              AND (cardinality($2) > 0 OR {CATEGORY} IS NULL \
                   OR {CATEGORY} <> ALL($6)) \
            GROUP BY a.currency"
        ))
        .bind::<DieselUuid, _>(user_id)
        .bind::<Array<DieselUuid>, _>(category_ids)
        .bind::<Nullable<Timestamptz>, _>(start_date)
        .bind::<Nullable<Timestamptz>, _>(end_date)
        .bind::<Array<DieselUuid>, _>(account_ids)
        .bind::<Array<DieselUuid>, _>(exclude_category_ids)
        .load::<CurrencySpending>(&mut conn)
        .map_err(|e| {
            tracing::error!(
                "Failed to calculate budget spending for user {}: {}",
                user_id,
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

/// Pick the active range for `date` from ranges ordered by
/// (start_date DESC, created_at DESC): the latest start_date covering the date.
/// Mirrors [`get_active_range`] for callers that loaded ranges in bulk.
pub fn pick_active_range(ranges: &[BudgetRange], date: NaiveDate) -> Option<&BudgetRange> {
    ranges
        .iter()
        .filter(|r| r.start_date <= date && r.end_date.is_none_or(|end| end >= date))
        .max_by(|a, b| {
            a.start_date
                .cmp(&b.start_date)
                .then(a.created_at.cmp(&b.created_at))
        })
}

/// Load ranges for many budgets in ONE query, ordered start_date DESC, created_at DESC.
pub async fn list_ranges_for_budgets(
    pool: &DbPool,
    budget_ids: Vec<Uuid>,
) -> Result<Vec<BudgetRange>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        budget_ranges::table
            .filter(budget_ranges::budget_id.eq_any(&budget_ids))
            .order((
                budget_ranges::start_date.desc(),
                budget_ranges::created_at.desc(),
            ))
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to list ranges for budgets: {}", e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Find one range of a budget (None if missing or on another budget).
pub async fn find_range(
    pool: &DbPool,
    budget_id: Uuid,
    range_id: Uuid,
) -> Result<Option<BudgetRange>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        budget_ranges::table
            .filter(budget_ranges::id.eq(range_id))
            .filter(budget_ranges::budget_id.eq(budget_id))
            .first(&mut conn)
            .optional()
            .map_err(|e| {
                tracing::error!("Failed to find range {}: {}", range_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Replace a range's editable fields.
pub async fn update_range(
    pool: &DbPool,
    range_id: Uuid,
    limit_amount: BigDecimal,
    period: crate::types::BudgetPeriod,
    start_date: NaiveDate,
    end_date: Option<NaiveDate>,
) -> Result<BudgetRange, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::update(budget_ranges::table.find(range_id))
            .set((
                budget_ranges::limit_amount.eq(limit_amount),
                budget_ranges::period.eq(period),
                budget_ranges::start_date.eq(start_date),
                budget_ranges::end_date.eq(end_date),
                budget_ranges::updated_at.eq(diesel::dsl::now),
            ))
            .get_result(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to update range {}: {}", range_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Delete a range unless it is the budget's last one, atomically.
/// Returns `Ok(false)` when refused because it is the last range.
pub async fn delete_range_unless_last(
    pool: &DbPool,
    budget_id: Uuid,
    range_id: Uuid,
) -> Result<bool, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        conn.transaction::<_, diesel::result::Error, _>(|conn| {
            // Lock the budget's ranges so two concurrent deletes cannot both pass.
            let ids: Vec<Uuid> = budget_ranges::table
                .filter(budget_ranges::budget_id.eq(budget_id))
                .select(budget_ranges::id)
                .for_update()
                .load(conn)?;
            if ids.len() <= 1 {
                return Ok(false);
            }
            diesel::delete(
                budget_ranges::table
                    .filter(budget_ranges::id.eq(range_id))
                    .filter(budget_ranges::budget_id.eq(budget_id)),
            )
            .execute(conn)?;
            Ok(true)
        })
        .map_err(|e| {
            tracing::error!("Failed to delete range {}: {}", range_id, e);
            ApiError::from(e)
        })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}
