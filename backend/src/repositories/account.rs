use bigdecimal::BigDecimal;
use diesel::prelude::*;
use std::collections::HashMap;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::account::{Account, NewAccount, UpdateAccount},
    repositories::{
        in_transaction,
        unit_value::{self, AccountValue, Scope},
    },
    schema::{accounts, transactions},
    types::{AccountType, CurrencyCode},
};

/// Create a new account
pub async fn create_account(
    pool: &DbPool,
    user_id: Uuid,
    new_account: NewAccount,
) -> Result<Account, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || create_account_conn(&mut conn, user_id, new_account))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::Internal
        })?
}

/// [`create_account`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn create_account_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    new_account: NewAccount,
) -> Result<Account, ApiError> {
    diesel::insert_into(accounts::table)
        .values(&new_account)
        .get_result(conn)
        .map_err(|e| {
            tracing::error!("Failed to create account for user {}: {}", user_id, e);
            ApiError::from(e)
        })
}

/// Find account by ID
pub async fn find_by_id(pool: &DbPool, account_id: Uuid) -> Result<Account, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        accounts::table
            .find(account_id)
            .first(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to find account by id {}: {}", account_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// List all accounts for a user
pub async fn list_by_user(pool: &DbPool, user_id: Uuid) -> Result<Vec<Account>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        accounts::table
            .filter(accounts::user_id.eq(user_id))
            .order(accounts::created_at.desc())
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to list accounts for user {}: {}", user_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Update account
pub async fn update_account(
    pool: &DbPool,
    account_id: Uuid,
    updates: UpdateAccount,
) -> Result<Account, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || update_account_conn(&mut conn, account_id, updates))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::Internal
        })?
}

/// [`update_account`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn update_account_conn(
    conn: &mut PgConnection,
    account_id: Uuid,
    updates: UpdateAccount,
) -> Result<Account, ApiError> {
    // Apply updates one at a time
    if let Some(name) = updates.name {
        diesel::update(accounts::table.find(account_id))
            .set(accounts::name.eq(name))
            .execute(conn)
            .map_err(|e| {
                tracing::error!("Failed to update account name {}: {}", account_id, e);
                ApiError::from(e)
            })?;
    }
    if let Some(account_type) = updates.account_type {
        diesel::update(accounts::table.find(account_id))
            .set(accounts::type_.eq(account_type))
            .execute(conn)
            .map_err(|e| {
                tracing::error!("Failed to update account type {}: {}", account_id, e);
                ApiError::from(e)
            })?;
    }
    if let Some(currency) = updates.currency {
        diesel::update(accounts::table.find(account_id))
            .set(accounts::currency.eq(currency))
            .execute(conn)
            .map_err(|e| {
                tracing::error!("Failed to update account currency {}: {}", account_id, e);
                ApiError::from(e)
            })?;
    }
    if let Some(notes) = updates.notes {
        diesel::update(accounts::table.find(account_id))
            .set(accounts::notes.eq(notes))
            .execute(conn)
            .map_err(|e| {
                tracing::error!("Failed to update account notes {}: {}", account_id, e);
                ApiError::from(e)
            })?;
    }

    // Return the updated account
    accounts::table.find(account_id).first(conn).map_err(|e| {
        tracing::error!("Failed to fetch updated account {}: {}", account_id, e);
        ApiError::from(e)
    })
}

/// Delete account
pub async fn delete_account(pool: &DbPool, account_id: Uuid) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::delete(accounts::table.find(account_id))
            .execute(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to delete account {}: {}", account_id, e);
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

/// An account's balance: the sum of its transactions, or its units x market price.
pub async fn calculate_balance(pool: &DbPool, account_id: Uuid) -> Result<BigDecimal, ApiError> {
    Ok(account_value(pool, account_id).await?.balance)
}

/// [`calculate_balance`], and how the balance came about.
pub async fn account_value(pool: &DbPool, account_id: Uuid) -> Result<AccountValue, ApiError> {
    in_transaction(pool, "account_value", move |conn| {
        let mut values = unit_value::values_conn(conn, Scope::Account(account_id))?;
        // Without transactions or units the balance is 0.
        Ok(values
            .remove(&account_id)
            .unwrap_or_else(|| AccountValue::ledger(BigDecimal::from(0))))
    })
    .await
}

/// List all accounts for a user, excluding DEBT pseudo-accounts
pub async fn list_by_user_excluding_debt(
    pool: &DbPool,
    user_id: Uuid,
) -> Result<Vec<Account>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        accounts::table
            .filter(accounts::user_id.eq(user_id))
            .filter(accounts::type_.ne(AccountType::Debt))
            .order(accounts::created_at.desc())
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!(
                    "Failed to list non-debt accounts for user {}: {}",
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

/// Find the DEBT pseudo-account for a given user and currency
pub async fn find_debt_account(
    pool: &DbPool,
    user_id: Uuid,
    currency: CurrencyCode,
) -> Result<Option<Account>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || find_debt_account_conn(&mut conn, user_id, currency))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::Internal
        })?
}

/// [`find_debt_account`] on an existing connection.
pub fn find_debt_account_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    currency: CurrencyCode,
) -> Result<Option<Account>, ApiError> {
    accounts::table
        .filter(accounts::user_id.eq(user_id))
        .filter(accounts::type_.eq(AccountType::Debt))
        .filter(accounts::currency.eq(currency))
        .first(conn)
        .optional()
        .map_err(|e| {
            tracing::error!(
                "Failed to find debt account for user {} currency {:?}: {}",
                user_id,
                currency,
                e
            );
            ApiError::from(e)
        })
}

/// [`get_or_create_debt_account`] on an existing connection, so a lazily created DEBT
/// account rolls back with the transaction that needed it (#116).
pub fn get_or_create_debt_account_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    currency: CurrencyCode,
) -> Result<Account, ApiError> {
    if let Some(account) = find_debt_account_conn(conn, user_id, currency)? {
        return Ok(account);
    }
    let account = create_account_conn(conn, user_id, new_debt_account(user_id, currency))?;
    tracing::info!(
        "Created DEBT account {} for user {} currency {:?}",
        account.id,
        user_id,
        currency
    );
    Ok(account)
}

fn new_debt_account(user_id: Uuid, currency: CurrencyCode) -> NewAccount {
    NewAccount {
        user_id,
        name: format!("Debts ({:?})", currency).to_uppercase(),
        account_type: AccountType::Debt,
        currency,
        notes: Some("System account for tracking expenses paid by others".to_string()),
    }
}

/// Find or lazily create a DEBT pseudo-account for a given user and currency.
/// DEBT accounts are hidden from the UI and excluded from net worth calculations.
pub async fn get_or_create_debt_account(
    pool: &DbPool,
    user_id: Uuid,
    currency: CurrencyCode,
) -> Result<Account, ApiError> {
    // Try to find an existing DEBT account for this currency
    if let Some(account) = find_debt_account(pool, user_id, currency).await? {
        return Ok(account);
    }

    // Create a new DEBT account for this currency
    let account = create_account(pool, user_id, new_debt_account(user_id, currency)).await?;

    tracing::info!(
        "Created DEBT account {} for user {} currency {:?}",
        account.id,
        user_id,
        currency
    );

    Ok(account)
}

/// Check if account has any transactions
pub async fn has_transactions(pool: &DbPool, account_id: Uuid) -> Result<bool, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        use diesel::dsl::count;

        let count: i64 = transactions::table
            .filter(transactions::account_id.eq(account_id))
            .select(count(transactions::id))
            .first(&mut conn)
            .map_err(|e| {
                tracing::error!(
                    "Failed to check transactions for account {}: {}",
                    account_id,
                    e
                );
                ApiError::from(e)
            })?;

        Ok(count > 0)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// The balance of every account of a user. Accounts without transactions or units are
/// absent from the map (callers treat as zero).
pub async fn balances_by_account(
    pool: &DbPool,
    user_id: Uuid,
) -> Result<HashMap<Uuid, BigDecimal>, ApiError> {
    Ok(values_by_account(pool, user_id)
        .await?
        .into_iter()
        .map(|(id, value)| (id, value.balance))
        .collect())
}

/// [`balances_by_account`], and how each balance came about.
pub async fn values_by_account(
    pool: &DbPool,
    user_id: Uuid,
) -> Result<HashMap<Uuid, AccountValue>, ApiError> {
    in_transaction(pool, "values_by_account", move |conn| {
        unit_value::values_conn(conn, Scope::User(user_id))
    })
    .await
}

/// List a user's non-DEBT accounts, optionally including archived ones.
pub async fn list_visible_by_user(
    pool: &DbPool,
    user_id: Uuid,
    include_archived: bool,
) -> Result<Vec<Account>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        let mut query = accounts::table
            .filter(accounts::user_id.eq(user_id))
            .filter(accounts::type_.ne(AccountType::Debt))
            .into_boxed();
        if !include_archived {
            query = query.filter(accounts::archived_at.is_null());
        }
        query
            .order(accounts::created_at.desc())
            .load(&mut conn)
            .map_err(|e| {
                tracing::error!("Failed to list accounts for user {}: {}", user_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Set or clear `archived_at` on an account.
pub async fn set_archived_at(
    pool: &DbPool,
    account_id: Uuid,
    archived_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<Account, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || set_archived_at_conn(&mut conn, account_id, archived_at))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::Internal
        })?
}

/// [`set_archived_at`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn set_archived_at_conn(
    conn: &mut PgConnection,
    account_id: Uuid,
    archived_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<Account, ApiError> {
    diesel::update(accounts::table.find(account_id))
        .set((
            accounts::archived_at.eq(archived_at),
            accounts::updated_at.eq(diesel::dsl::now),
        ))
        .get_result(conn)
        .map_err(|e| {
            tracing::error!("Failed to set archived_at on account {}: {}", account_id, e);
            ApiError::from(e)
        })
}
