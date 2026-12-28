use chrono::{DateTime, Utc};
use diesel::prelude::*;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::bank_provider::{BankProviderRecord, NewBankProvider},
    schema::bank_providers,
};

/// Create a new bank provider connection
pub async fn create(
    pool: &DbPool,
    new_provider: NewBankProvider,
) -> Result<BankProviderRecord, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::insert_into(bank_providers::table)
            .values(&new_provider)
            .get_result::<BankProviderRecord>(&mut conn)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Database error creating bank provider: {}", e);
        ApiError::from(e)
    })
}

/// Find a bank provider by ID
pub async fn find_by_id(pool: &DbPool, id: Uuid) -> Result<Option<BankProviderRecord>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        bank_providers::table
            .find(id)
            .first::<BankProviderRecord>(&mut conn)
            .optional()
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

/// Find a bank provider by account ID
pub async fn find_by_account_id(
    pool: &DbPool,
    account_id: Uuid,
) -> Result<Option<BankProviderRecord>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        bank_providers::table
            .filter(bank_providers::account_id.eq(account_id))
            .first::<BankProviderRecord>(&mut conn)
            .optional()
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

/// List all bank providers for a user
pub async fn list_by_user(
    pool: &DbPool,
    user_id: Uuid,
) -> Result<Vec<BankProviderRecord>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        bank_providers::table
            .filter(bank_providers::user_id.eq(user_id))
            .order(bank_providers::created_at.desc())
            .load::<BankProviderRecord>(&mut conn)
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

/// Store refreshed credentials, only if the row still has `expected_version`.
///
/// Bumps `credentials_version`. Returns `None` when the version no longer
/// matches (the connection was reconnected or disconnected meanwhile); nothing
/// is written in that case.
pub async fn update_credentials(
    pool: &DbPool,
    id: Uuid,
    expected_version: i32,
    credentials: serde_json::Value,
) -> Result<Option<BankProviderRecord>, ApiError> {
    run(pool, "updating credentials", move |conn| {
        diesel::update(
            bank_providers::table
                .filter(bank_providers::id.eq(id))
                .filter(bank_providers::credentials_version.eq(expected_version)),
        )
        .set((
            bank_providers::credentials.eq(credentials),
            bank_providers::credentials_version.eq(bank_providers::credentials_version + 1),
            bank_providers::updated_at.eq(Utc::now()),
        ))
        .get_result::<BankProviderRecord>(conn)
        .optional()
    })
    .await
}

/// Reconnect an existing connection in place (new OAuth tokens).
///
/// Keeps the row id, so its import history keeps deduplicating. Clears
/// `external_account_id` so the user picks the bank account again, reactivates
/// the row, clears `disconnected_at` and the old consent's expiry, and bumps
/// `credentials_version`.
pub async fn reconnect(
    pool: &DbPool,
    id: Uuid,
    credentials: serde_json::Value,
) -> Result<BankProviderRecord, ApiError> {
    run(pool, "reconnecting bank provider", move |conn| {
        diesel::update(bank_providers::table.find(id))
            .set((
                bank_providers::credentials.eq(credentials),
                bank_providers::external_account_id.eq(None::<String>),
                bank_providers::is_active.eq(true),
                bank_providers::disconnected_at.eq(None::<DateTime<Utc>>),
                bank_providers::consent_expires_at.eq(None::<DateTime<Utc>>),
                bank_providers::credentials_version.eq(bank_providers::credentials_version + 1),
                bank_providers::updated_at.eq(Utc::now()),
            ))
            .get_result::<BankProviderRecord>(conn)
    })
    .await
}

/// Update the external account ID (after user selects which bank account to link)
pub async fn update_external_account_id(
    pool: &DbPool,
    id: Uuid,
    external_account_id: &str,
) -> Result<BankProviderRecord, ApiError> {
    let external_id = external_account_id.to_string();
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::update(bank_providers::table.find(id))
            .set((
                bank_providers::external_account_id.eq(Some(external_id)),
                bank_providers::updated_at.eq(Utc::now()),
            ))
            .get_result::<BankProviderRecord>(&mut conn)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Database error updating external account ID: {}", e);
        ApiError::from(e)
    })
}

/// Update last_sync_at, only if the row still has `expected_version`.
///
/// Returns `false` when the connection changed during the sync (nothing written).
pub async fn update_last_sync(
    pool: &DbPool,
    id: Uuid,
    expected_version: i32,
) -> Result<bool, ApiError> {
    let rows = run(pool, "updating last_sync_at", move |conn| {
        diesel::update(
            bank_providers::table
                .filter(bank_providers::id.eq(id))
                .filter(bank_providers::credentials_version.eq(expected_version)),
        )
        .set((
            bank_providers::last_sync_at.eq(Some(Utc::now())),
            bank_providers::updated_at.eq(Utc::now()),
        ))
        .execute(conn)
    })
    .await?;
    Ok(rows == 1)
}

/// Store when the bank's consent lapses, only if the row still has
/// `expected_version`.
///
/// Returns `false` when the connection changed meanwhile (nothing written), so
/// an old consent's date never lands on a reconnected row.
pub async fn update_consent_expiry(
    pool: &DbPool,
    id: Uuid,
    expected_version: i32,
    consent_expires_at: Option<DateTime<Utc>>,
) -> Result<bool, ApiError> {
    let rows = run(pool, "updating consent expiry", move |conn| {
        diesel::update(
            bank_providers::table
                .filter(bank_providers::id.eq(id))
                .filter(bank_providers::credentials_version.eq(expected_version)),
        )
        .set((
            bank_providers::consent_expires_at.eq(consent_expires_at),
            bank_providers::updated_at.eq(Utc::now()),
        ))
        .execute(conn)
    })
    .await?;
    Ok(rows == 1)
}

/// Mark consent as expired (`is_active = false`, `disconnected_at` stays NULL),
/// only if the row still has `expected_version`.
///
/// Returns `false` when the connection changed meanwhile (e.g. a reconnect
/// during the sync); the row is left untouched so the new tokens stay active.
pub async fn deactivate(pool: &DbPool, id: Uuid, expected_version: i32) -> Result<bool, ApiError> {
    let rows = run(pool, "deactivating bank provider", move |conn| {
        diesel::update(
            bank_providers::table
                .filter(bank_providers::id.eq(id))
                .filter(bank_providers::credentials_version.eq(expected_version)),
        )
        .set((
            bank_providers::is_active.eq(false),
            bank_providers::updated_at.eq(Utc::now()),
        ))
        .execute(conn)
    })
    .await?;
    Ok(rows == 1)
}

/// Disconnect: keep the row and its import history, wipe the credentials,
/// set `is_active = false` and `disconnected_at = now()`, bump the version.
///
/// The row is only removed when its account is deleted (FK cascade).
pub async fn disconnect(pool: &DbPool, id: Uuid) -> Result<BankProviderRecord, ApiError> {
    run(pool, "disconnecting bank provider", move |conn| {
        diesel::update(bank_providers::table.find(id))
            .set((
                bank_providers::credentials.eq(serde_json::Value::Null),
                bank_providers::is_active.eq(false),
                bank_providers::disconnected_at.eq(Some(Utc::now())),
                bank_providers::consent_expires_at.eq(None::<DateTime<Utc>>),
                bank_providers::credentials_version.eq(bank_providers::credentials_version + 1),
                bank_providers::updated_at.eq(Utc::now()),
            ))
            .get_result::<BankProviderRecord>(conn)
    })
    .await
}

/// Run a blocking Diesel closure on a pooled connection.
async fn run<T, F>(pool: &DbPool, what: &'static str, f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce(&mut PgConnection) -> QueryResult<T> + Send + 'static,
{
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || f(&mut conn))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::InternalWithMessage("Task execution error".to_string())
        })?
        .map_err(|e| {
            tracing::error!("Database error {}: {}", what, e);
            ApiError::from(e)
        })
}
