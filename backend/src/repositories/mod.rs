// Repository modules for database operations
pub mod account;
pub mod analytics;
pub mod api_key;
pub mod background_job;
pub mod balance_check;
pub mod bank_provider;
pub mod bank_sync;
pub mod budget;
pub mod category;
pub mod csv_layout;
pub mod debt_transaction_metadata;
pub mod holding;
pub mod ignored_drift;
pub mod investment_provider;
pub mod market_price;
pub mod payment;
pub mod person;
pub mod person_split_config;
pub mod schedule;
pub mod split_group;
pub mod split_group_config;
pub mod split_link_review;
pub mod split_provider;
pub mod split_sync_record;
pub mod transaction;
pub mod transaction_part;
pub mod transfer;
pub mod unit_value;
pub mod user;
pub mod user_preferences;
pub mod vest;
pub mod zerodha;

use diesel::Connection;
use diesel::PgConnection;

use crate::{DbPool, errors::ApiError};

/// Run `f` against a single pooled connection inside ONE database transaction.
///
/// Every public repository function here takes its own connection from the pool, which
/// is fine for a single statement and wrong for a sequence that must be all-or-nothing:
/// a service that writes, then validates, then returns an error leaves the writes
/// committed. `update_transaction` did exactly that, so a refused edit committed half
/// of itself.
///
/// This generalises the private `run` helper in `repositories::analytics` (pool.get,
/// `spawn_blocking`, hand `&mut PgConnection` to a closure) and adds
/// `Connection::transaction`, so returning `Err` from `f` rolls back everything it did.
/// `ApiError` carries `#[from] diesel::result::Error`, which is what lets it be the
/// transaction's error type directly.
///
/// The closure is synchronous by necessity: a connection cannot be held across an
/// `.await`. Repository functions usable inside it are the `*_conn` variants, which the
/// async ones delegate to so there is one implementation of each query rather than two.
pub async fn in_transaction<T, F>(pool: &DbPool, what: &'static str, f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce(&mut PgConnection) -> Result<T, ApiError> + Send + 'static,
{
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    // `conn` is a PooledConnection, whose own `transaction` hands the closure
    // `&mut PooledConnection`. Deref to `&mut PgConnection` so callers can be written
    // against the plain connection type that every `*_conn` repository fn takes.
    tokio::task::spawn_blocking(move || conn.transaction(|c| f(&mut *c)))
        .await
        .map_err(|e| {
            tracing::error!("Task join error in '{}': {}", what, e);
            ApiError::InternalWithMessage("Task execution error".to_string())
        })?
}
