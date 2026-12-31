use crate::{
    DbPool,
    errors::ApiError,
    models::investment_provider::{InvestmentProviderRecord, NewInvestmentProvider},
    repositories::in_transaction,
    schema::{accounts, investment_providers, users},
};
use diesel::prelude::*;
use uuid::Uuid;

/// Create a new investment provider, unless its brokerage account already feeds another of
/// the user's accounts. That is a conflict naming the other account.
pub async fn create(
    pool: &DbPool,
    new_provider: NewInvestmentProvider,
) -> Result<InvestmentProviderRecord, ApiError> {
    in_transaction(pool, "connect investment provider", move |conn| {
        // One connect at a time per user, so two at once cannot both find nothing.
        users::table
            .find(new_provider.user_id)
            .select(users::id)
            .for_no_key_update()
            .first::<Uuid>(conn)?;

        if let Some(external_ref) = &new_provider.external_account_ref {
            let fed = investment_providers::table
                .inner_join(accounts::table)
                .filter(investment_providers::user_id.eq(new_provider.user_id))
                .filter(investment_providers::provider_type.eq(new_provider.provider_type))
                .filter(investment_providers::external_account_ref.eq(external_ref))
                .filter(investment_providers::is_active.eq(true))
                .filter(accounts::archived_at.is_null())
                .order((investment_providers::created_at, investment_providers::id))
                .select(accounts::name)
                .first::<String>(conn)
                .optional()?;
            if let Some(name) = fed {
                return Err(ApiError::Conflict(format!(
                    "This {broker} account already feeds \"{name}\". Use a key from another \
                     {broker} account, or disconnect \"{name}\" first.",
                    broker = new_provider.provider_type.label()
                )));
            }
        }

        Ok(diesel::insert_into(investment_providers::table)
            .values(&new_provider)
            .get_result::<InvestmentProviderRecord>(conn)?)
    })
    .await
}

/// The user's connections to the same brokerage made before `provider`, oldest first, each
/// with the name of the account it feeds. Archived accounts never sync, so they are left out.
pub async fn list_older_feeding(
    pool: &DbPool,
    provider: &InvestmentProviderRecord,
) -> Result<Vec<(InvestmentProviderRecord, String)>, ApiError> {
    let (id, user_id, provider_type, created_at) = (
        provider.id,
        provider.user_id,
        provider.provider_type,
        provider.created_at,
    );
    in_transaction(pool, "list older investment providers", move |conn| {
        Ok(investment_providers::table
            .inner_join(accounts::table)
            .filter(investment_providers::user_id.eq(user_id))
            .filter(investment_providers::provider_type.eq(provider_type))
            .filter(investment_providers::is_active.eq(true))
            .filter(accounts::archived_at.is_null())
            .filter(
                investment_providers::created_at.lt(created_at).or(
                    investment_providers::created_at
                        .eq(created_at)
                        .and(investment_providers::id.lt(id)),
                ),
            )
            .order((investment_providers::created_at, investment_providers::id))
            .select((InvestmentProviderRecord::as_select(), accounts::name))
            .load(conn)?)
    })
    .await
}

/// Store which brokerage account a connection's key belongs to.
pub async fn set_external_account_ref(
    pool: &DbPool,
    id: Uuid,
    external_ref: String,
) -> Result<(), ApiError> {
    in_transaction(pool, "store brokerage account", move |conn| {
        diesel::update(investment_providers::table.find(id))
            .set(investment_providers::external_account_ref.eq(external_ref))
            .execute(conn)?;
        Ok(())
    })
    .await
}

/// Find an investment provider by ID
pub async fn find_by_id(
    pool: &DbPool,
    id: Uuid,
) -> Result<Option<InvestmentProviderRecord>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        investment_providers::table
            .find(id)
            .first::<InvestmentProviderRecord>(&mut conn)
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

/// Find an investment provider by account ID
pub async fn find_by_account_id(
    pool: &DbPool,
    account_id: Uuid,
) -> Result<Option<InvestmentProviderRecord>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        investment_providers::table
            .filter(investment_providers::account_id.eq(account_id))
            .first::<InvestmentProviderRecord>(&mut conn)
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

/// List all investment providers for a user
pub async fn list_by_user(
    pool: &DbPool,
    user_id: Uuid,
) -> Result<Vec<InvestmentProviderRecord>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        investment_providers::table
            .filter(investment_providers::user_id.eq(user_id))
            .order(investment_providers::created_at.desc())
            .load::<InvestmentProviderRecord>(&mut conn)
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

/// List active investment providers for a user, oldest first, so that of two connections
/// to one brokerage account the one that keeps syncing goes first (used by sync job)
pub async fn list_active_by_user(
    pool: &DbPool,
    user_id: Uuid,
) -> Result<Vec<InvestmentProviderRecord>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        investment_providers::table
            .filter(investment_providers::user_id.eq(user_id))
            .filter(investment_providers::is_active.eq(true))
            .order((investment_providers::created_at, investment_providers::id))
            .load::<InvestmentProviderRecord>(&mut conn)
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

/// Delete an investment provider by ID
pub async fn delete(pool: &DbPool, id: Uuid) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::delete(investment_providers::table.find(id)).execute(&mut conn)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Database error deleting investment provider: {}", e);
        ApiError::from(e)
    })?;

    Ok(())
}
