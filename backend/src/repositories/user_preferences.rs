use std::collections::HashMap;

use diesel::prelude::*;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::{
        account::Account,
        user_preferences::{
            NewUserDefaultAccount, NewUserPreferences, UserPreferences, UserPreferencesResponse,
        },
    },
    schema::{accounts, user_default_accounts, user_preferences},
    types::{AccountType, CurrencyCode},
};

/// Load the stored preferences row, if the user has ever saved one.
pub async fn find(pool: &DbPool, user_id: Uuid) -> Result<Option<UserPreferences>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        user_preferences::table
            .find(user_id)
            .select(UserPreferences::as_select())
            .first(&mut conn)
            .optional()
            .map_err(|e| {
                tracing::error!("Failed to load preferences for user {}: {}", user_id, e);
                ApiError::from(e)
            })
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// Stored preferences, or the defaults when no row exists (rows are created lazily).
pub async fn get_or_default(
    pool: &DbPool,
    user_id: Uuid,
) -> Result<UserPreferencesResponse, ApiError> {
    Ok(find(pool, user_id)
        .await?
        .map(UserPreferencesResponse::from)
        .unwrap_or_else(UserPreferencesResponse::defaults))
}

/// Insert or fully replace the user's preferences row.
pub async fn upsert(pool: &DbPool, prefs: NewUserPreferences) -> Result<UserPreferences, ApiError> {
    super::in_transaction(pool, "upsert_preferences", move |conn| {
        upsert_conn(conn, &prefs)
    })
    .await
}

/// [`upsert`] on the caller's connection.
pub fn upsert_conn(
    conn: &mut PgConnection,
    prefs: &NewUserPreferences,
) -> Result<UserPreferences, ApiError> {
    diesel::insert_into(user_preferences::table)
        .values(prefs)
        .on_conflict(user_preferences::user_id)
        .do_update()
        .set((prefs, user_preferences::updated_at.eq(diesel::dsl::now)))
        .returning(UserPreferences::as_returning())
        .get_result(conn)
        .map_err(|e| {
            tracing::error!(
                "Failed to upsert preferences for user {}: {}",
                prefs.user_id,
                e
            );
            ApiError::from(e)
        })
}

/// The user's default accounts that can still be used. A stored default is skipped while
/// its account is archived or no longer in that currency.
pub async fn default_accounts(
    pool: &DbPool,
    user_id: Uuid,
) -> Result<HashMap<CurrencyCode, Account>, ApiError> {
    super::in_transaction(pool, "default_accounts", move |conn| {
        let rows: Vec<Account> = user_default_accounts::table
            .inner_join(accounts::table)
            .filter(user_default_accounts::user_id.eq(user_id))
            .filter(accounts::user_id.eq(user_id))
            .filter(accounts::currency.eq(user_default_accounts::currency))
            .filter(accounts::type_.ne(AccountType::Debt))
            .filter(accounts::archived_at.is_null())
            .select(accounts::all_columns)
            .load(conn)?;
        Ok(rows.into_iter().map(|a| (a.currency, a)).collect())
    })
    .await
}

/// Store exactly these default accounts, dropping any others. The caller has checked them.
pub fn replace_default_accounts_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    wanted: &HashMap<CurrencyCode, Uuid>,
) -> Result<(), ApiError> {
    diesel::delete(user_default_accounts::table.filter(user_default_accounts::user_id.eq(user_id)))
        .execute(conn)?;
    let rows: Vec<NewUserDefaultAccount> = wanted
        .iter()
        .map(|(&currency, &account_id)| NewUserDefaultAccount {
            user_id,
            currency,
            account_id,
        })
        .collect();
    diesel::insert_into(user_default_accounts::table)
        .values(&rows)
        .execute(conn)?;
    Ok(())
}
