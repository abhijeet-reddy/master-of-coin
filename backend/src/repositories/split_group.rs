use diesel::prelude::*;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::split_group::{NewSplitGroup, NewSplitGroupMember, SplitGroup, SplitGroupMember},
    schema::{split_group_members, split_groups},
};

/// Create a split group.
///
/// `UNIQUE (user_id, name)` means a duplicate name surfaces as a Diesel unique
/// violation rather than silently creating a second group the owner cannot tell apart
/// in the picker. That becomes a 409 via the `UniqueViolation` arm in
/// `ApiError::into_response`, which is pinned by
/// `test_duplicate_group_name_is_a_conflict_not_a_server_error`.
pub async fn create_group(pool: &DbPool, new_group: NewSplitGroup) -> Result<SplitGroup, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || create_group_conn(&mut conn, new_group))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::InternalWithMessage("Task execution error".to_string())
        })?
}

/// [`create_group`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn create_group_conn(
    conn: &mut PgConnection,
    new_group: NewSplitGroup,
) -> Result<SplitGroup, ApiError> {
    diesel::insert_into(split_groups::table)
        .values(&new_group)
        .get_result::<SplitGroup>(conn)
        .map_err(|e| {
            tracing::error!("Failed to create split group: {}", e);
            ApiError::from(e)
        })
}

/// Find a split group by id.
///
/// Does NOT filter by `user_id`: ownership is checked in the handler, matching
/// `repositories::person`.
pub async fn find_by_id(pool: &DbPool, group_id: Uuid) -> Result<SplitGroup, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        split_groups::table
            .find(group_id)
            .first::<SplitGroup>(&mut conn)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| match e {
        diesel::result::Error::NotFound => ApiError::NotFound("Split group not found".to_string()),
        other => {
            tracing::error!("Database error: {}", other);
            ApiError::from(other)
        }
    })
}

/// All of a user's split groups, name-ordered for a stable picker.
pub async fn list_by_user(pool: &DbPool, user_id: Uuid) -> Result<Vec<SplitGroup>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        split_groups::table
            .filter(split_groups::user_id.eq(user_id))
            .order(split_groups::name.asc())
            .load::<SplitGroup>(&mut conn)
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

/// Rename a split group.
pub async fn rename_group(
    pool: &DbPool,
    group_id: Uuid,
    name: String,
) -> Result<SplitGroup, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        diesel::update(split_groups::table.find(group_id))
            .set(split_groups::name.eq(name))
            .get_result::<SplitGroup>(&mut conn)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Failed to rename split group: {}", e);
        ApiError::from(e)
    })
}

/// Delete a split group.
///
/// Members and the provider config cascade. Transactions do NOT: the FK is
/// `ON DELETE SET NULL`, so labelled transactions survive with a null group and
/// their split rows untouched. Deleting a group must never touch the ledger.
pub async fn delete_group(pool: &DbPool, group_id: Uuid) -> Result<(), ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    let deleted = tokio::task::spawn_blocking(move || {
        diesel::delete(split_groups::table.find(group_id)).execute(&mut conn)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Failed to delete split group: {}", e);
        ApiError::from(e)
    })?;

    if deleted == 0 {
        return Err(ApiError::NotFound("Split group not found".to_string()));
    }

    Ok(())
}

/// Member rows of one group, in a TOTAL order.
///
/// `created_at` alone is not a total order here: `set_members` deletes and re-inserts
/// every member in ONE statement inside one transaction, and Postgres `now()` is
/// transaction-scoped, so every row of a group shares an identical `created_at` and the
/// remaining order is whatever the plan happens to produce. `person_id` breaks the tie.
///
/// No current caller is known to be order-sensitive, and the money cannot be: under
/// logger-pays-least every member takes the same share, so member order can never change
/// any member's amount. This is a trap for the next reader rather than a live defect, and
/// it is cheaper to remove than to document.
pub async fn list_members(
    pool: &DbPool,
    group_id: Uuid,
) -> Result<Vec<SplitGroupMember>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        split_group_members::table
            .filter(split_group_members::split_group_id.eq(group_id))
            .order((
                split_group_members::created_at.asc(),
                split_group_members::person_id.asc(),
            ))
            .load::<SplitGroupMember>(&mut conn)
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

/// Member rows for several groups at once, so a list endpoint avoids N+1.
pub async fn list_members_for_groups(
    pool: &DbPool,
    group_ids: Vec<Uuid>,
) -> Result<Vec<SplitGroupMember>, ApiError> {
    if group_ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        split_group_members::table
            .filter(split_group_members::split_group_id.eq_any(group_ids))
            // Same tiebreak as `list_members`, for the same reason.
            .order((
                split_group_members::created_at.asc(),
                split_group_members::person_id.asc(),
            ))
            .load::<SplitGroupMember>(&mut conn)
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

/// Replace a group's membership with exactly `person_ids`.
///
/// Delete-then-insert inside ONE database transaction. That is safe here, unlike on
/// the `transaction_splits` path, because a member row carries no identity anything
/// else points at: no sync record, no amount, nothing to orphan. Replacing
/// membership also deliberately does not touch any already-created
/// `transaction_splits`, which is what makes "editing a group leaves synced history
/// alone" true by construction rather than by a check.
pub async fn set_members(
    pool: &DbPool,
    group_id: Uuid,
    person_ids: Vec<Uuid>,
) -> Result<Vec<SplitGroupMember>, ApiError> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || set_members_conn(&mut conn, group_id, person_ids))
        .await
        .map_err(|e| {
            tracing::error!("Task join error: {}", e);
            ApiError::InternalWithMessage("Task execution error".to_string())
        })?
}

/// [`set_members`] on an existing connection, for use inside
/// `repositories::in_transaction`.
pub fn set_members_conn(
    conn: &mut PgConnection,
    group_id: Uuid,
    person_ids: Vec<Uuid>,
) -> Result<Vec<SplitGroupMember>, ApiError> {
    conn.transaction::<Vec<SplitGroupMember>, diesel::result::Error, _>(|conn| {
        diesel::delete(
            split_group_members::table.filter(split_group_members::split_group_id.eq(group_id)),
        )
        .execute(conn)?;

        if person_ids.is_empty() {
            return Ok(Vec::new());
        }

        let new_members: Vec<NewSplitGroupMember> = person_ids
            .into_iter()
            .map(|person_id| NewSplitGroupMember {
                split_group_id: group_id,
                person_id,
            })
            .collect();

        diesel::insert_into(split_group_members::table)
            .values(&new_members)
            .get_results::<SplitGroupMember>(conn)
    })
    .map_err(|e| {
        tracing::error!("Failed to set split group members: {}", e);
        ApiError::from(e)
    })
}

/// How many live transactions carry each group's label, in one grouped query.
///
/// A group with no live transactions is absent from the map; callers read it as 0.
pub async fn count_transactions_for_groups(
    pool: &DbPool,
    group_ids: Vec<Uuid>,
) -> Result<std::collections::HashMap<Uuid, i64>, ApiError> {
    use crate::schema::transactions;

    if group_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }

    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    let rows = tokio::task::spawn_blocking(move || {
        transactions::table
            .filter(transactions::split_group_id.eq_any(group_ids))
            .filter(transactions::is_deleted.eq(false))
            .group_by(transactions::split_group_id)
            .select((transactions::split_group_id, diesel::dsl::count_star()))
            .load::<(Option<Uuid>, i64)>(&mut conn)
    })
    .await
    .map_err(|e| {
        tracing::error!("Task join error: {}", e);
        ApiError::InternalWithMessage("Task execution error".to_string())
    })?
    .map_err(|e| {
        tracing::error!("Database error: {}", e);
        ApiError::from(e)
    })?;

    Ok(rows
        .into_iter()
        .filter_map(|(group_id, count)| group_id.map(|group_id| (group_id, count)))
        .collect())
}

/// How many transactions currently carry this group's label.
pub async fn count_transactions(pool: &DbPool, group_id: Uuid) -> Result<i64, ApiError> {
    use crate::schema::transactions;

    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::InternalWithMessage("Failed to get database connection".to_string())
    })?;

    tokio::task::spawn_blocking(move || {
        transactions::table
            .filter(transactions::split_group_id.eq(group_id))
            .filter(transactions::is_deleted.eq(false))
            .count()
            .get_result::<i64>(&mut conn)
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
