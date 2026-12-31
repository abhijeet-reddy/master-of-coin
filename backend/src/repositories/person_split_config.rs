use crate::{
    DbPool,
    errors::ApiError,
    models::{NewPersonSplitConfig, PersonSplitConfig},
    schema::{people, person_split_configs},
};
use diesel::prelude::*;
use uuid::Uuid;

use super::in_transaction;

/// Find person split config by person ID
pub async fn find_by_person_id(
    pool: &DbPool,
    person_id: Uuid,
) -> Result<Option<PersonSplitConfig>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        person_split_configs::table
            .filter(person_split_configs::person_id.eq(person_id))
            .first::<PersonSplitConfig>(&mut conn)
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

/// Split configs for several people in one query, so a list endpoint avoids N+1.
///
/// `person_split_configs` is `UNIQUE(person_id)`, so there is at most one row per person.
pub async fn find_by_person_ids(
    pool: &DbPool,
    person_ids: Vec<Uuid>,
) -> Result<Vec<PersonSplitConfig>, ApiError> {
    if person_ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        person_split_configs::table
            .filter(person_split_configs::person_id.eq_any(person_ids))
            .load::<PersonSplitConfig>(&mut conn)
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

/// The people linked on a provider: `(external_user_id, person id, name)`.
pub async fn list_linked_people(
    pool: &DbPool,
    split_provider_id: Uuid,
) -> Result<Vec<(String, Uuid, String)>, ApiError> {
    in_transaction(pool, "list linked people", move |conn| {
        Ok(person_split_configs::table
            .inner_join(people::table)
            .filter(person_split_configs::split_provider_id.eq(split_provider_id))
            .order((people::name.asc(), people::id.asc()))
            .select((
                person_split_configs::external_user_id,
                people::id,
                people::name,
            ))
            .load(conn)?)
    })
    .await
}

/// Create or update person split config (upsert)
pub async fn upsert_config(
    pool: &DbPool,
    new_config: NewPersonSplitConfig,
) -> Result<PersonSplitConfig, ApiError> {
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
    conn: &mut diesel::PgConnection,
    new_config: NewPersonSplitConfig,
) -> Result<PersonSplitConfig, ApiError> {
    diesel::insert_into(person_split_configs::table)
        .values(&new_config)
        .on_conflict(person_split_configs::person_id)
        .do_update()
        .set((
            person_split_configs::split_provider_id.eq(&new_config.split_provider_id),
            person_split_configs::external_user_id.eq(&new_config.external_user_id),
            person_split_configs::updated_at.eq(diesel::dsl::now),
        ))
        .get_result::<PersonSplitConfig>(conn)
        .map_err(|e| {
            tracing::error!("Failed to upsert person split config: {}", e);
            ApiError::from(e)
        })
}

/// Delete person split config
pub async fn delete_config(pool: &DbPool, person_id: Uuid) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    let deleted = tokio::task::spawn_blocking(move || {
        diesel::delete(
            person_split_configs::table.filter(person_split_configs::person_id.eq(person_id)),
        )
        .execute(&mut conn)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Failed to delete person split config: {}", e);
        ApiError::from(e)
    })?;

    if deleted == 0 {
        return Err(ApiError::NotFound(
            "Person split config not found".to_string(),
        ));
    }

    Ok(())
}

/// Find person split config by external user ID and provider ID
pub async fn find_by_external_user_id(
    pool: &DbPool,
    external_user_id: &str,
    split_provider_id: Uuid,
) -> Result<Option<PersonSplitConfig>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    let ext_id = external_user_id.to_string();
    tokio::task::spawn_blocking(move || {
        find_by_external_user_id_conn(&mut conn, &ext_id, split_provider_id)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
}

/// [`find_by_external_user_id`] on an existing connection.
pub fn find_by_external_user_id_conn(
    conn: &mut diesel::PgConnection,
    external_user_id: &str,
    split_provider_id: Uuid,
) -> Result<Option<PersonSplitConfig>, ApiError> {
    person_split_configs::table
        .filter(person_split_configs::external_user_id.eq(external_user_id))
        .filter(person_split_configs::split_provider_id.eq(split_provider_id))
        .first::<PersonSplitConfig>(conn)
        .optional()
        .map_err(|e| {
            tracing::error!("Database error: {}", e);
            ApiError::from(e)
        })
}

/// The person's provider mapping, on a caller-supplied connection.
///
/// `person_split_configs` is UNIQUE on `person_id`, so a person maps to at most one
/// provider. Used by the carry-forward to pick an anchor row that actually belongs to the
/// provider whose expense is being carried: `result_splits.first()` could otherwise park a
/// Splitwise expense on a SplitPro-only row, where nothing would ever read it again.
pub fn find_by_person_id_conn(
    conn: &mut diesel::PgConnection,
    person_id: Uuid,
) -> Result<Option<PersonSplitConfig>, ApiError> {
    Ok(person_split_configs::table
        .filter(person_split_configs::person_id.eq(person_id))
        .first::<PersonSplitConfig>(conn)
        .optional()?)
}

/// The providers these people are on.
pub fn provider_ids_conn(
    conn: &mut PgConnection,
    person_ids: &[Uuid],
) -> Result<std::collections::HashSet<Uuid>, ApiError> {
    Ok(person_split_configs::table
        .filter(person_split_configs::person_id.eq_any(person_ids))
        .select(person_split_configs::split_provider_id)
        .load::<Uuid>(conn)?
        .into_iter()
        .collect())
}
