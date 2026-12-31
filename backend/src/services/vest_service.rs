//! Vesting schedules: planning them, and what the user answers when a day has come (#379).
//!
//! Scheduled units are in no balance. Only [`answer`] adds units, as many as the user says
//! arrived, and it does so once: the account is locked, and a vest that was answered is
//! refused.

use std::collections::{HashMap, HashSet};

use bigdecimal::BigDecimal;
use chrono::{Days, NaiveDate, Utc};
use diesel::PgConnection;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::{
        holding::NewHoldingChange,
        vest::{DueVest, NewVest, SetVestsRequest, Vest, VestAnswer, VestRequest, VestResponse},
    },
    repositories::{
        account, holding, in_transaction,
        unit_value::{self, Prices, Scope, ValuedAccount},
        vest,
    },
    services::holding_service::{check_cash, check_some_units, current_holding, lock_valued},
    types::{HoldingChangeKind, VestStatus},
    utils::decimal::{money_string, plain_string},
};

/// More than any grant has, so a slip can't store thousands.
const MAX_VESTS: usize = 200;
const MAX_GRANT_NAME: usize = 100;
/// How far ahead a vest can be planned, or put off.
const MAX_DAYS_AHEAD: u64 = 366 * 20;

fn invalid<T>(text: impl Into<String>) -> Result<T, ApiError> {
    Err(ApiError::Validation(text.into()))
}

pub fn response(account: &ValuedAccount, vest: &Vest, today: NaiveDate) -> VestResponse {
    VestResponse {
        id: vest.id,
        holding_id: vest.holding_id,
        symbol: account
            .holding(vest.holding_id)
            .map(|holding| holding.symbol.clone())
            .unwrap_or_default(),
        grant_name: vest.grant_name.clone(),
        day: vest.day,
        units: plain_string(&vest.units),
        ask_again_on: vest.ask_again_on,
        due: vest.is_due(today),
    }
}

fn check(holding_id: Uuid, wanted: &VestRequest) -> Result<NewVest, ApiError> {
    check_some_units(&wanted.units)?;
    if wanted.day > Utc::now().date_naive() + Days::new(MAX_DAYS_AHEAD) {
        return invalid("Choose a vest date within the next 20 years.");
    }
    let grant_name = wanted.grant_name.as_deref().map(str::trim);
    if grant_name.is_some_and(|name| name.chars().count() > MAX_GRANT_NAME) {
        return invalid(format!(
            "Keep the grant's name under {MAX_GRANT_NAME} characters."
        ));
    }
    Ok(NewVest {
        holding_id,
        grant_name: grant_name.filter(|name| !name.is_empty()).map(String::from),
        day: wanted.day,
        units: wanted.units.clone(),
    })
}

/// Replace the vests of a holding that are still to come. Returns the account.
pub async fn set_schedule(
    pool: &DbPool,
    user_id: Uuid,
    holding_id: Uuid,
    request: SetVestsRequest,
) -> Result<Uuid, ApiError> {
    if request.vests.len() > MAX_VESTS {
        return invalid(format!("A schedule can have at most {MAX_VESTS} dates."));
    }
    in_transaction(pool, "set vesting schedule", move |conn| {
        let (_, account_id) = holding::find_owned_conn(conn, user_id, holding_id)?;
        let valued = lock_valued(conn, user_id, account_id)?;
        current_holding(&valued, holding_id)?;
        let mut before: HashMap<Uuid, &Vest> = valued
            .vests()
            .iter()
            .filter(|vest| vest.holding_id == holding_id)
            .map(|vest| (vest.id, vest))
            .collect();

        let mut added = Vec::new();
        let mut seen = HashSet::new();
        for wanted in &request.vests {
            let after = check(holding_id, wanted)?;
            let Some(id) = wanted.id else {
                added.push(after);
                continue;
            };
            if !seen.insert(id) {
                return invalid("A vest date is listed twice.");
            }
            let Some(existing) = before.remove(&id) else {
                return Err(ApiError::Conflict(
                    "One of these vests was answered or removed meanwhile. Close this and open \
                     the schedule again."
                        .to_string(),
                ));
            };
            vest::update_conn(conn, existing, &after)?;
        }
        let removed: Vec<Uuid> = before.into_keys().collect();
        vest::delete_conn(conn, &removed)?;
        vest::insert_conn(conn, &added)?;
        Ok(account_id)
    })
    .await
}

/// What happened on a vest day. Units and cash are stored together or not at all, and a
/// second answer changes nothing. Returns the account.
pub async fn answer(
    pool: &DbPool,
    user_id: Uuid,
    vest_id: Uuid,
    answer: VestAnswer,
) -> Result<Uuid, ApiError> {
    in_transaction(pool, "answer vest", move |conn| {
        let account_id = vest::account_of_conn(conn, user_id, vest_id)?;
        // Locks the account, so a second answer waits here and then finds the first.
        let valued = lock_valued(conn, user_id, account_id)?;
        let vest = vest::find_conn(conn, vest_id)?;
        current_holding(&valued, vest.holding_id)?;
        if vest.status != VestStatus::Scheduled {
            return Err(ApiError::Conflict(
                "This vest was already answered. Nothing was changed.".to_string(),
            ));
        }
        let today = Utc::now().date_naive();
        // Somewhere it is already tomorrow.
        if vest.day > today + Days::new(1) {
            return invalid("This vest date hasn't come yet. Change the schedule instead.");
        }
        match answer {
            VestAnswer::Received { units, cash } => {
                receive(conn, &valued, &vest, units, cash)?;
                vest::answer_conn(conn, vest.id, VestStatus::Received)?;
            }
            VestAnswer::NotYet { ask_again_on } => {
                if ask_again_on <= today {
                    return invalid("Choose a later day to be asked again.");
                }
                if ask_again_on > today + Days::new(MAX_DAYS_AHEAD) {
                    return invalid("Choose a day within the next 20 years.");
                }
                vest::ask_again_conn(conn, vest.id, ask_again_on)?;
            }
            VestAnswer::NotVested => {
                vest::answer_conn(conn, vest.id, VestStatus::NotVested)?;
            }
        }
        Ok(account_id)
    })
    .await
}

fn receive(
    conn: &mut PgConnection,
    valued: &ValuedAccount,
    vest: &Vest,
    units: BigDecimal,
    cash: Option<BigDecimal>,
) -> Result<(), ApiError> {
    check_some_units(&units)?;
    if units > vest.units {
        return invalid(format!(
            "Only {} were due. Add any others with Change units.",
            plain_string(&vest.units)
        ));
    }
    let cash_amount = match cash {
        Some(total) => {
            check_cash(&total)?;
            total - valued.cash(None)
        }
        None => BigDecimal::default(),
    };
    let period = valued.current_period();
    holding::insert_change_conn(
        conn,
        NewHoldingChange {
            period_id: period.id,
            holding_id: Some(vest.holding_id),
            // A vest from before the account was valued by units counts from its first day.
            day: vest.day.max(period.starts_on),
            kind: HoldingChangeKind::Vest,
            note: Some(format!(
                "{} of {} received",
                plain_string(&units),
                plain_string(&vest.units)
            )),
            units,
            cash_amount,
            vest_id: Some(vest.id),
        },
    )?;
    Ok(())
}

/// The vests to ask the user about, oldest first. Archived accounts are left alone.
pub async fn due(pool: &DbPool, user_id: Uuid) -> Result<Vec<DueVest>, ApiError> {
    let accounts: HashMap<Uuid, _> = account::list_visible_by_user(pool, user_id, false)
        .await?
        .into_iter()
        .map(|account| (account.id, account))
        .collect();
    in_transaction(pool, "due vests", move |conn| {
        let today = Utc::now().date_naive();
        let mut due = Vec::new();
        for valued in unit_value::load_conn(conn, Scope::User(user_id), Prices::Latest)? {
            let Some(account) = accounts.get(&valued.account_id) else {
                continue;
            };
            let cash = money_string(&valued.cash(None));
            for vest in valued.vests().iter().filter(|vest| vest.is_due(today)) {
                due.push(DueVest {
                    vest: response(&valued, vest, today),
                    account_id: account.id,
                    account_name: account.name.clone(),
                    currency: account.currency,
                    cash: cash.clone(),
                });
            }
        }
        due.sort_by(|a, b| {
            (a.vest.day, &a.account_name, a.vest.id).cmp(&(b.vest.day, &b.account_name, b.vest.id))
        });
        Ok(due)
    })
    .await
}
