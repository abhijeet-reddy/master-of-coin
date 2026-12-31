//! Vesting schedules (#379).

use chrono::{NaiveDate, Utc};
use diesel::prelude::*;
use uuid::Uuid;

use crate::errors::ApiError;
use crate::models::vest::{NewVest, Vest};
use crate::schema::{account_value_periods, accounts, holdings, vests};
use crate::types::VestStatus;

/// The vests of these holdings that nobody has answered, soonest first.
pub fn scheduled_conn(
    conn: &mut PgConnection,
    holding_ids: &[Uuid],
) -> Result<Vec<Vest>, ApiError> {
    Ok(vests::table
        .filter(vests::holding_id.eq_any(holding_ids))
        .filter(vests::status.eq(VestStatus::Scheduled))
        .order((vests::day, vests::created_at, vests::id))
        .select(Vest::as_select())
        .load(conn)?)
}

/// The account a user's vest is in. Another user's vest is not found.
pub fn account_of_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    vest_id: Uuid,
) -> Result<Uuid, ApiError> {
    vests::table
        .inner_join(
            holdings::table.inner_join(account_value_periods::table.inner_join(accounts::table)),
        )
        .filter(vests::id.eq(vest_id))
        .filter(accounts::user_id.eq(user_id))
        .select(accounts::id)
        .first(conn)
        .optional()?
        .ok_or_else(|| ApiError::NotFound("Vest not found".to_string()))
}

pub fn find_conn(conn: &mut PgConnection, vest_id: Uuid) -> Result<Vest, ApiError> {
    Ok(vests::table
        .find(vest_id)
        .select(Vest::as_select())
        .first(conn)?)
}

pub fn insert_conn(conn: &mut PgConnection, new: &[NewVest]) -> Result<(), ApiError> {
    diesel::insert_into(vests::table)
        .values(new)
        .execute(conn)?;
    Ok(())
}

/// Change a scheduled vest. A new day is asked about when it comes.
pub fn update_conn(
    conn: &mut PgConnection,
    before: &Vest,
    after: &NewVest,
) -> Result<(), ApiError> {
    let ask_again_on = before.ask_again_on.filter(|_| before.day == after.day);
    diesel::update(vests::table.find(before.id))
        .set((
            vests::grant_name.eq(&after.grant_name),
            vests::day.eq(after.day),
            vests::units.eq(&after.units),
            vests::ask_again_on.eq(ask_again_on),
        ))
        .execute(conn)?;
    Ok(())
}

pub fn delete_conn(conn: &mut PgConnection, ids: &[Uuid]) -> Result<(), ApiError> {
    diesel::delete(vests::table.filter(vests::id.eq_any(ids))).execute(conn)?;
    Ok(())
}

pub fn ask_again_conn(
    conn: &mut PgConnection,
    vest_id: Uuid,
    day: NaiveDate,
) -> Result<(), ApiError> {
    diesel::update(vests::table.find(vest_id))
        .set(vests::ask_again_on.eq(day))
        .execute(conn)?;
    Ok(())
}

/// Close a vest for good.
pub fn answer_conn(
    conn: &mut PgConnection,
    vest_id: Uuid,
    status: VestStatus,
) -> Result<(), ApiError> {
    diesel::update(vests::table.find(vest_id))
        .set((vests::status.eq(status), vests::answered_at.eq(Utc::now())))
        .execute(conn)?;
    Ok(())
}
