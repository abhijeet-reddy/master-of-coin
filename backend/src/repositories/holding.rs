//! Accounts valued by units: their periods, holdings and dated changes (#418).
//!
//! What they are worth is worked out in [`super::unit_value`].

use bigdecimal::BigDecimal;
use chrono::{DateTime, NaiveDate, Utc};
use diesel::prelude::*;
use uuid::Uuid;

use crate::errors::ApiError;
use crate::models::account::Account;
use crate::models::holding::{
    Holding, HoldingChange, NewHolding, NewHoldingChange, NewValuePeriod, ValuePeriod,
};
use crate::schema::{
    account_value_periods, accounts, background_jobs, holding_changes, holdings,
    investment_providers,
};
use crate::types::{CurrencyCode, InvestmentProviderType, JobType, ValueMethod};

/// Load a user's account and keep it locked until the transaction ends, so two changes at
/// once cannot both sell the same units. Another user's account is not found.
pub fn lock_account_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    account_id: Uuid,
) -> Result<Account, ApiError> {
    accounts::table
        .filter(accounts::id.eq(account_id))
        .filter(accounts::user_id.eq(user_id))
        .for_no_key_update()
        .first(conn)
        .optional()?
        .ok_or_else(|| ApiError::NotFound("Account not found".to_string()))
}

pub fn insert_period_conn(
    conn: &mut PgConnection,
    period: NewValuePeriod,
) -> Result<ValuePeriod, ApiError> {
    Ok(diesel::insert_into(account_value_periods::table)
        .values(&period)
        .returning(ValuePeriod::as_returning())
        .get_result(conn)?)
}

/// Let a period start earlier, for a change dated before it.
pub fn start_period_on_conn(
    conn: &mut PgConnection,
    period_id: Uuid,
    day: NaiveDate,
) -> Result<(), ApiError> {
    diesel::update(account_value_periods::table.find(period_id))
        .set(account_value_periods::starts_on.eq(day))
        .execute(conn)?;
    Ok(())
}

pub fn insert_holding_conn(
    conn: &mut PgConnection,
    holding: NewHolding,
) -> Result<Holding, ApiError> {
    Ok(diesel::insert_into(holdings::table)
        .values(&holding)
        .returning(Holding::as_returning())
        .get_result(conn)?)
}

pub fn insert_change_conn(
    conn: &mut PgConnection,
    change: NewHoldingChange,
) -> Result<HoldingChange, ApiError> {
    Ok(diesel::insert_into(holding_changes::table)
        .values(&change)
        .returning(HoldingChange::as_returning())
        .get_result(conn)?)
}

/// A user's holding and the account it is in. Another user's holding is not found.
pub fn find_owned_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    holding_id: Uuid,
) -> Result<(Holding, Uuid), ApiError> {
    holdings::table
        .inner_join(account_value_periods::table.inner_join(accounts::table))
        .filter(holdings::id.eq(holding_id))
        .filter(accounts::user_id.eq(user_id))
        .select((Holding::as_select(), accounts::id))
        .first(conn)
        .optional()?
        .ok_or_else(|| ApiError::NotFound("Holding not found".to_string()))
}

/// Keep what a provider reports as the average price paid.
pub fn set_average_price_conn(
    conn: &mut PgConnection,
    holding_id: Uuid,
    average_price: Option<&BigDecimal>,
) -> Result<(), ApiError> {
    diesel::update(holdings::table.find(holding_id))
        .set(holdings::average_price.eq(average_price))
        .execute(conn)?;
    Ok(())
}

/// The provider that keeps an account up to date, if any.
pub fn synced_from_conn(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<InvestmentProviderType>, ApiError> {
    Ok(investment_providers::table
        .filter(investment_providers::account_id.eq(account_id))
        .filter(investment_providers::is_active.eq(true))
        .select(investment_providers::provider_type)
        .first(conn)
        .optional()?)
}

/// Delete a holding with its changes, their cash side included.
pub fn delete_holding_conn(conn: &mut PgConnection, holding_id: Uuid) -> Result<(), ApiError> {
    diesel::delete(holdings::table.find(holding_id)).execute(conn)?;
    Ok(())
}

/// Store an exchange rate on every holding of the user that needs it.
pub fn set_rate_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    (from, into): (CurrencyCode, CurrencyCode),
    rate: &BigDecimal,
    day: NaiveDate,
) -> Result<(), ApiError> {
    let periods = account_value_periods::table
        .inner_join(accounts::table)
        .filter(accounts::user_id.eq(user_id))
        .filter(accounts::currency.eq(into))
        .select(account_value_periods::id);
    diesel::update(
        holdings::table
            .filter(holdings::currency.eq(from))
            .filter(holdings::period_id.eq_any(periods)),
    )
    .set((holdings::rate.eq(rate), holdings::rate_day.eq(day)))
    .execute(conn)?;
    Ok(())
}

/// Users with an account valued by units and no price refresh created since `since`.
pub fn users_without_refresh_since_conn(
    conn: &mut PgConnection,
    since: DateTime<Utc>,
) -> Result<Vec<Uuid>, ApiError> {
    let refreshed = background_jobs::table
        .filter(background_jobs::job_type.eq(JobType::PriceRefresh))
        .filter(background_jobs::created_at.ge(since))
        .select(background_jobs::user_id);
    // An account that has since left the method costs an empty job at most.
    Ok(holdings::table
        .inner_join(account_value_periods::table.inner_join(accounts::table))
        .filter(account_value_periods::method.eq(ValueMethod::Units))
        .filter(accounts::archived_at.is_null())
        .filter(accounts::user_id.ne_all(refreshed))
        .select(accounts::user_id)
        .distinct()
        .load(conn)?)
}
