use diesel::prelude::*;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::debt_transaction_metadata::{DebtTransactionMetadata, NewDebtTransactionMetadata},
    schema::debt_transaction_metadata,
};

/// Create debt transaction metadata (links a transaction to the person who paid)
pub async fn create_metadata(
    pool: &DbPool,
    new_metadata: NewDebtTransactionMetadata,
) -> Result<DebtTransactionMetadata, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || create_metadata_conn(&mut conn, new_metadata))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::Internal
        })?
}

/// [`create_metadata`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn create_metadata_conn(
    conn: &mut PgConnection,
    new_metadata: NewDebtTransactionMetadata,
) -> Result<DebtTransactionMetadata, ApiError> {
    diesel::insert_into(debt_transaction_metadata::table)
        .values(&new_metadata)
        .get_result(conn)
        .map_err(|e| {
            tracing::error!("Failed to create debt transaction metadata: {}", e);
            ApiError::from(e)
        })
}

/// Find debt transaction metadata by transaction ID
pub async fn find_by_transaction_id(
    pool: &DbPool,
    transaction_id: Uuid,
) -> Result<Option<DebtTransactionMetadata>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        debt_transaction_metadata::table
            .filter(debt_transaction_metadata::transaction_id.eq(transaction_id))
            .first(&mut conn)
            .optional()
            .map_err(|e| {
                tracing::error!(
                    "Failed to find debt metadata for transaction {}: {}",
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

/// Delete debt transaction metadata by transaction ID
pub async fn delete_by_transaction_id(pool: &DbPool, transaction_id: Uuid) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || delete_by_transaction_id_conn(&mut conn, transaction_id))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::Internal
        })?
}

/// [`delete_by_transaction_id`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn delete_by_transaction_id_conn(
    conn: &mut PgConnection,
    transaction_id: Uuid,
) -> Result<(), ApiError> {
    diesel::delete(
        debt_transaction_metadata::table
            .filter(debt_transaction_metadata::transaction_id.eq(transaction_id)),
    )
    .execute(conn)
    .map_err(|e| {
        tracing::error!(
            "Failed to delete debt metadata for transaction {}: {}",
            transaction_id,
            e
        );
        ApiError::from(e)
    })
    .map(|_| ())
}

/// Update the expense details (total_cost and expense_participants) on existing debt metadata.
pub async fn update_expense_details(
    pool: &DbPool,
    transaction_id: Uuid,
    total_cost: bigdecimal::BigDecimal,
    expense_participants: Option<serde_json::Value>,
) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    tokio::task::spawn_blocking(move || {
        update_expense_details_conn(&mut conn, transaction_id, total_cost, expense_participants)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::Internal
    })?
}

/// [`update_expense_details`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn update_expense_details_conn(
    conn: &mut PgConnection,
    transaction_id: Uuid,
    total_cost: bigdecimal::BigDecimal,
    expense_participants: Option<serde_json::Value>,
) -> Result<(), ApiError> {
    diesel::update(
        debt_transaction_metadata::table
            .filter(debt_transaction_metadata::transaction_id.eq(transaction_id)),
    )
    .set((
        debt_transaction_metadata::total_cost.eq(&total_cost),
        debt_transaction_metadata::expense_participants.eq(&expense_participants),
    ))
    .execute(conn)
    .map_err(|e| {
        tracing::error!(
            "Failed to update expense details for transaction {}: {}",
            transaction_id,
            e
        );
        ApiError::from(e)
    })
    .map(|_| ())
}
