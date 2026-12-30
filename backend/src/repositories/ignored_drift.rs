//! Drift items the user chose to leave as they are (#41).

use std::collections::HashSet;

use diesel::prelude::*;
use diesel::upsert::excluded;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::drift_detection::{IgnoredDriftItem, NewIgnoredDriftItem},
    schema::{ignored_drift_items, transactions},
};

/// Everything the user ignores.
pub async fn list_by_user(pool: &DbPool, user_id: Uuid) -> Result<Vec<IgnoredDriftItem>, ApiError> {
    super::in_transaction(pool, "list_ignored_drift_items", move |conn| {
        Ok(ignored_drift_items::table
            .filter(ignored_drift_items::user_id.eq(user_id))
            .select(IgnoredDriftItem::as_select())
            .load(conn)?)
    })
    .await
}

/// Ignore these items. One that is already ignored takes the new difference.
pub fn upsert_conn(conn: &mut PgConnection, items: &[NewIgnoredDriftItem]) -> Result<(), ApiError> {
    use ignored_drift_items as t;
    diesel::insert_into(t::table)
        .values(items)
        .on_conflict((
            t::user_id,
            t::transaction_id,
            t::provider_type,
            t::external_expense_id,
        ))
        .do_update()
        .set(t::difference.eq(excluded(t::difference)))
        .execute(conn)?;
    Ok(())
}

/// Stop ignoring these items, whatever difference they were ignored with.
pub fn delete_conn(conn: &mut PgConnection, items: &[NewIgnoredDriftItem]) -> Result<(), ApiError> {
    use ignored_drift_items as t;
    for item in items {
        diesel::delete(
            t::table
                .filter(t::user_id.eq(item.user_id))
                .filter(t::transaction_id.is_not_distinct_from(item.transaction_id))
                .filter(t::provider_type.is_not_distinct_from(item.provider_type.clone()))
                .filter(t::external_expense_id.is_not_distinct_from(&item.external_expense_id)),
        )
        .execute(conn)?;
    }
    Ok(())
}

/// Which of these transactions the user still has, in the trash or not.
pub fn existing_transactions_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    ids: &[Uuid],
) -> Result<HashSet<Uuid>, ApiError> {
    let found: Vec<Uuid> = transactions::table
        .filter(transactions::user_id.eq(user_id))
        .filter(transactions::id.eq_any(ids))
        .select(transactions::id)
        .load(conn)?;
    Ok(found.into_iter().collect())
}
