use diesel::prelude::*;
use uuid::Uuid;

use super::in_transaction;
use crate::{
    DbPool,
    errors::ApiError,
    models::{
        SplitGroup,
        split_group_config::{NewSplitGroupConfig, SplitGroupConfig},
    },
    schema::{split_group_configs, split_groups},
};

/// The group's mapping for one specific provider.
///
/// This is the lookup the push path uses: it already knows which provider it is
/// pushing to, so it asks for that provider's mapping rather than guessing.
pub async fn find_by_group_and_provider(
    pool: &DbPool,
    split_group_id: Uuid,
    split_provider_id: Uuid,
) -> Result<Option<SplitGroupConfig>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        split_group_configs::table
            .filter(split_group_configs::split_group_id.eq(split_group_id))
            .filter(split_group_configs::split_provider_id.eq(split_provider_id))
            .first::<SplitGroupConfig>(&mut conn)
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

/// Every provider mapping a group has.
pub async fn list_by_group(
    pool: &DbPool,
    split_group_id: Uuid,
) -> Result<Vec<SplitGroupConfig>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        // Ordered so a group mapped on BOTH providers resolves deterministically.
        // Callers that take the first row (the group response, and the config
        // get/delete endpoints) were otherwise acting on whichever row Postgres
        // happened to return, which made "unlink provider group" nondeterministic.
        split_group_configs::table
            .filter(split_group_configs::split_group_id.eq(split_group_id))
            .order((
                split_group_configs::created_at.asc(),
                split_group_configs::id.asc(),
            ))
            .load::<SplitGroupConfig>(&mut conn)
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

/// Every provider mapping for several groups in one query, so a list endpoint avoids N+1.
///
/// Same `(created_at ASC, id ASC)` order as `list_by_group`, so the first row seen for a
/// group is the same mapping `list_by_group(..).next()` would pick.
pub async fn list_by_groups(
    pool: &DbPool,
    split_group_ids: Vec<Uuid>,
) -> Result<Vec<SplitGroupConfig>, ApiError> {
    if split_group_ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        split_group_configs::table
            .filter(split_group_configs::split_group_id.eq_any(split_group_ids))
            .order((
                split_group_configs::created_at.asc(),
                split_group_configs::id.asc(),
            ))
            .load::<SplitGroupConfig>(&mut conn)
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

/// Create or replace the mapping for one (group, provider) pair.
///
/// Conflicts on the composite key, not on `split_group_id` alone, so re-mapping on
/// Splitwise leaves a SplitPro mapping intact.
pub async fn upsert_config(
    pool: &DbPool,
    new_config: NewSplitGroupConfig,
) -> Result<SplitGroupConfig, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || upsert_config_conn(&mut conn, new_config))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::InternalWithMessage("Task execution error".to_string())
        })?
}

/// [`upsert_config`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn upsert_config_conn(
    conn: &mut PgConnection,
    new_config: NewSplitGroupConfig,
) -> Result<SplitGroupConfig, ApiError> {
    diesel::insert_into(split_group_configs::table)
        .values(&new_config)
        .on_conflict((
            split_group_configs::split_group_id,
            split_group_configs::split_provider_id,
        ))
        .do_update()
        .set((
            split_group_configs::external_group_id.eq(&new_config.external_group_id),
            split_group_configs::updated_at.eq(diesel::dsl::now),
        ))
        .get_result::<SplitGroupConfig>(conn)
        .map_err(|e| {
            tracing::error!("Failed to upsert split group config: {}", e);
            ApiError::from(e)
        })
}

/// The oldest split group linked to this provider group, if any.
pub fn find_group_by_external_id_conn(
    conn: &mut PgConnection,
    split_provider_id: Uuid,
    external_group_id: &str,
) -> Result<Option<SplitGroup>, ApiError> {
    Ok(split_group_configs::table
        .inner_join(split_groups::table)
        .filter(split_group_configs::split_provider_id.eq(split_provider_id))
        .filter(split_group_configs::external_group_id.eq(external_group_id))
        .order((
            split_group_configs::created_at.asc(),
            split_group_configs::id.asc(),
        ))
        .select(split_groups::all_columns)
        .first::<SplitGroup>(conn)
        .optional()?)
}

/// The split groups linked on a provider: `(external_group_id, split group id, name)`.
pub async fn list_linked_groups(
    pool: &DbPool,
    split_provider_id: Uuid,
) -> Result<Vec<(String, Uuid, String)>, ApiError> {
    in_transaction(pool, "list linked split groups", move |conn| {
        Ok(split_group_configs::table
            .inner_join(split_groups::table)
            .filter(split_group_configs::split_provider_id.eq(split_provider_id))
            .order((split_groups::name.asc(), split_groups::id.asc()))
            .select((
                split_group_configs::external_group_id,
                split_groups::id,
                split_groups::name,
            ))
            .load(conn)?)
    })
    .await
}

/// Remove a group's mapping for one provider.
pub async fn delete_config(
    pool: &DbPool,
    split_group_id: Uuid,
    split_provider_id: Uuid,
) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    let deleted = tokio::task::spawn_blocking(move || {
        diesel::delete(
            split_group_configs::table
                .filter(split_group_configs::split_group_id.eq(split_group_id))
                .filter(split_group_configs::split_provider_id.eq(split_provider_id)),
        )
        .execute(&mut conn)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Failed to delete split group config: {}", e);
        ApiError::from(e)
    })?;

    if deleted == 0 {
        return Err(ApiError::NotFound(
            "Split group config not found".to_string(),
        ));
    }

    Ok(())
}
