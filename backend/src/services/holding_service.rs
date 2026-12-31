//! Accounts valued by units x market price: starting, changing and reading them (#418).
//!
//! Nothing here books a transaction. Every change is dated and stored in
//! `holding_changes`; what the account is worth follows from those and the stored prices,
//! in [`crate::repositories::unit_value`].

use std::collections::HashMap;

use bigdecimal::{BigDecimal, Signed, Zero};
use chrono::{Days, NaiveDate, Utc};
use diesel::PgConnection;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::{
        account::Account,
        holding::{
            AccountHoldings, AddHoldingRequest, HoldingChangeRequest, HoldingChangeResponse,
            HoldingRequest, HoldingResponse, Instrument, MoveRequest, NewHolding, NewHoldingChange,
            NewValuePeriod, SetValueMethodRequest, StartUnitsRequest, ValueHistory, ValuePoint,
        },
    },
    repositories::{
        account, holding, in_transaction, investment_provider, market_price,
        unit_value::{self, Prices, ValuedAccount},
    },
    services::{
        price_service::{PriceService, parse_instrument},
        vest_service,
    },
    types::{AccountType, CurrencyCode, HoldingChangeKind, InvestmentProviderType, ValueMethod},
    utils::decimal::{is_finer_than_cents, money_string, plain_string},
};

/// Decimals of a unit that are stored.
const UNIT_DECIMALS: i64 = 10;
/// Digits before the decimal point that fit the columns.
const MAX_AMOUNT: i64 = 1_000_000_000_000_000;
/// How far back `value_history` goes at most: what the price source has.
const MAX_HISTORY_DAYS: u16 = 366;
const DEFAULT_HISTORY_DAYS: u16 = 90;

/// Units that passed every check and have a price and an exchange rate.
pub struct PreparedHolding {
    instrument: Instrument,
    units: BigDecimal,
    rate: BigDecimal,
}

/// What an account holds when it starts being valued by units, ready to be stored.
pub struct PreparedStart {
    cash: BigDecimal,
    holdings: Vec<PreparedHolding>,
}

fn invalid<T>(text: impl Into<String>) -> Result<T, ApiError> {
    Err(ApiError::Validation(text.into()))
}

fn check_units(units: &BigDecimal) -> Result<(), ApiError> {
    if units.is_negative() || units >= &BigDecimal::from(MAX_AMOUNT) {
        return invalid("Enter a number of units, 0 or more.");
    }
    if units.fractional_digit_count() > UNIT_DECIMALS {
        return invalid(format!(
            "Units can have at most {UNIT_DECIMALS} decimal places."
        ));
    }
    Ok(())
}

pub(super) fn check_some_units(units: &BigDecimal) -> Result<(), ApiError> {
    check_units(units)?;
    if units.is_zero() {
        return invalid("Enter the number of units.");
    }
    Ok(())
}

pub(super) fn check_cash(cash: &BigDecimal) -> Result<(), ApiError> {
    if cash.is_negative() || cash >= &BigDecimal::from(MAX_AMOUNT) {
        return invalid("Enter an amount of cash, 0 or more.");
    }
    if is_finer_than_cents(cash) {
        return invalid("Cash can have at most 2 decimal places.");
    }
    Ok(())
}

fn check_price(price: &BigDecimal) -> Result<(), ApiError> {
    if !price.is_positive() || price >= &BigDecimal::from(MAX_AMOUNT) {
        return invalid("Enter the price of one unit, more than 0.");
    }
    // One more would be lost when a price in pounds is stored in pence.
    if price.fractional_digit_count() > UNIT_DECIMALS {
        return invalid(format!(
            "A price can have at most {UNIT_DECIMALS} decimal places."
        ));
    }
    Ok(())
}

/// Check what an account starts with, and fetch the prices it needs. Runs before the
/// account is written, so nothing is locked while a price source answers.
pub async fn prepare_start(
    prices: &PriceService,
    user_id: Uuid,
    account_currency: CurrencyCode,
    request: StartUnitsRequest,
) -> Result<PreparedStart, ApiError> {
    let cash = request.cash.unwrap_or_default();
    check_cash(&cash)?;
    let mut holdings: Vec<PreparedHolding> = Vec::new();
    for wanted in request.holdings {
        let prepared = prepare_holding(prices, user_id, account_currency, wanted).await?;
        if holdings.iter().any(|h| {
            h.instrument.symbol == prepared.instrument.symbol
                && h.instrument.exchange == prepared.instrument.exchange
        }) {
            return invalid(format!(
                "{} is listed twice. Add its units together.",
                prepared.instrument.symbol
            ));
        }
        holdings.push(prepared);
    }
    Ok(PreparedStart { cash, holdings })
}

async fn prepare_holding(
    prices: &PriceService,
    user_id: Uuid,
    account_currency: CurrencyCode,
    request: HoldingRequest,
) -> Result<PreparedHolding, ApiError> {
    // 0 is for a grant of which nothing has vested yet.
    check_units(&request.units)?;
    let instrument = parse_instrument(request.instrument)?;
    let rate = prices.rate(instrument.currency, account_currency).await?;
    match request.price {
        Some(price) => {
            check_price(&price)?;
            prices.set_price(user_id, &instrument, &price).await?;
        }
        None => {
            if let Err(problem) = prices.ensure_price(user_id, &instrument).await? {
                return invalid(format!(
                    "There is no price for {}: {} Type a price to go on.",
                    instrument.symbol, problem
                ));
            }
        }
    }
    Ok(PreparedHolding {
        instrument,
        units: request.units,
        rate,
    })
}

/// Begin valuing an account by units, from today.
pub fn start_conn(
    conn: &mut PgConnection,
    account_id: Uuid,
    start: PreparedStart,
) -> Result<(), ApiError> {
    let today = Utc::now().date_naive();
    let period = holding::insert_period_conn(
        conn,
        NewValuePeriod {
            account_id,
            method: ValueMethod::Units,
            starts_on: today,
            opening_balance: BigDecimal::zero(),
        },
    )?;
    let change = |holding_id, units, cash_amount| NewHoldingChange {
        period_id: period.id,
        holding_id,
        day: today,
        kind: HoldingChangeKind::Start,
        units,
        cash_amount,
        note: None,
        vest_id: None,
    };
    if !start.cash.is_zero() {
        holding::insert_change_conn(conn, change(None, BigDecimal::zero(), start.cash))?;
    }
    for prepared in start.holdings {
        let units = prepared.units.clone();
        let id = insert_holding(conn, period.id, prepared, today)?;
        if !units.is_zero() {
            holding::insert_change_conn(conn, change(Some(id), units, BigDecimal::zero()))?;
        }
    }
    Ok(())
}

fn insert_holding(
    conn: &mut PgConnection,
    period_id: Uuid,
    prepared: PreparedHolding,
    today: NaiveDate,
) -> Result<Uuid, ApiError> {
    let instrument = prepared.instrument;
    let stored = holding::insert_holding_conn(
        conn,
        NewHolding {
            period_id,
            symbol: instrument.symbol,
            exchange: instrument.exchange,
            name: instrument.name,
            kind: instrument.kind,
            currency: instrument.currency,
            quoted_in_pence: instrument.quoted_in_pence,
            rate: prepared.rate,
            rate_day: today,
            average_price: None,
        },
    )?;
    Ok(stored.id)
}

/// A user's account. Another user's is not found, exactly like one that doesn't exist.
pub async fn owned_account(
    pool: &DbPool,
    user_id: Uuid,
    account_id: Uuid,
) -> Result<Account, ApiError> {
    let not_found = || ApiError::NotFound("Account not found".to_string());
    match account::find_by_id(pool, account_id).await {
        Ok(account) if account.user_id == user_id => Ok(account),
        Ok(_) | Err(ApiError::Database(diesel::result::Error::NotFound)) => Err(not_found()),
        Err(e) => Err(e),
    }
}

/// Switch between units x price and a value that follows the account's transactions.
/// Neither direction books a transaction, and the history before the switch stays.
pub async fn set_method(
    pool: &DbPool,
    prices: &PriceService,
    user_id: Uuid,
    account_id: Uuid,
    request: SetValueMethodRequest,
) -> Result<(), ApiError> {
    let account = owned_account(pool, user_id, account_id).await?;
    if account.account_type != AccountType::Investment {
        return invalid("Only investment accounts can be valued by units.");
    }
    let start = match request.method {
        ValueMethod::Ledger => None,
        ValueMethod::Units => {
            let provider = investment_provider::find_by_account_id(pool, account_id).await?;
            if provider.is_some() {
                return invalid(
                    "This account is synced from a provider. Disconnect it before you value \
                     the account by units.",
                );
            }
            let units = request.units.unwrap_or(StartUnitsRequest {
                cash: None,
                holdings: Vec::new(),
            });
            Some(prepare_start(prices, user_id, account.currency, units).await?)
        }
    };
    in_transaction(pool, "set value method", move |conn| {
        holding::lock_account_conn(conn, user_id, account_id)?;
        refuse_synced(conn, account_id)?;
        let valued = unit_value::load_account_conn(conn, account_id, Prices::Latest)?;
        let by_units = valued.as_ref().filter(|valued| valued.is_units());
        match (start, by_units) {
            (Some(_), Some(_)) => invalid("This account is already valued by its units."),
            (Some(start), None) => start_conn(conn, account_id, start),
            (None, None) => Ok(()),
            (None, Some(valued)) => {
                let today = Utc::now().date_naive();
                holding::insert_period_conn(
                    conn,
                    NewValuePeriod {
                        account_id,
                        method: ValueMethod::Ledger,
                        starts_on: today,
                        // Transactions dated later are added when their day is counted.
                        opening_balance: valued.value_on(today),
                    },
                )?;
                Ok(())
            }
        }
    })
    .await
}

/// A provider sets the units of the accounts it reads, so a change by hand would be undone
/// by the next read.
fn refuse_synced(conn: &mut PgConnection, account_id: Uuid) -> Result<(), ApiError> {
    match holding::synced_from_conn(conn, account_id)? {
        Some(provider) if provider != InvestmentProviderType::Trading212 => invalid(format!(
            "The units come from {}. Disconnect the account to change them by hand.",
            provider.label()
        )),
        _ => Ok(()),
    }
}

/// Lock an account and load it, refusing one that isn't valued by units, or whose units
/// come from a provider.
pub(super) fn lock_valued(
    conn: &mut PgConnection,
    user_id: Uuid,
    account_id: Uuid,
) -> Result<ValuedAccount, ApiError> {
    holding::lock_account_conn(conn, user_id, account_id)?;
    refuse_synced(conn, account_id)?;
    unit_value::load_account_conn(conn, account_id, Prices::Latest)?
        .filter(ValuedAccount::is_units)
        .ok_or_else(|| ApiError::Validation("This account is not valued by units.".to_string()))
}

/// Refuse a day a change can't have. A change from before the account was valued by units
/// moves that start back, unless another history is already there.
fn admit_day(
    conn: &mut PgConnection,
    valued: &ValuedAccount,
    day: NaiveDate,
) -> Result<(), ApiError> {
    // Somewhere it is already tomorrow.
    if day > Utc::now().date_naive() + Days::new(1) {
        return invalid("Choose today or an earlier day.");
    }
    let period = valued.current_period();
    if day >= period.starts_on {
        return Ok(());
    }
    if valued.first_period().id != period.id || valued.has_ledger_history() {
        return invalid(format!(
            "This account has been valued by units since {}. Choose that day or a later one.",
            period.starts_on.format("%-d %b %Y")
        ));
    }
    holding::start_period_on_conn(conn, period.id, day)
}

/// The day up to which "now" counts: everything, when the change is dated today.
fn as_of(day: NaiveDate) -> Option<NaiveDate> {
    (day < Utc::now().date_naive()).then_some(day)
}

/// Add units of something to an account, bought on a day.
pub async fn add_holding(
    pool: &DbPool,
    prices: &PriceService,
    user_id: Uuid,
    account_id: Uuid,
    request: AddHoldingRequest,
) -> Result<(), ApiError> {
    let account = owned_account(pool, user_id, account_id).await?;
    let cash = request.cash.unwrap_or_default();
    check_cash(&cash)?;
    let prepared = prepare_holding(prices, user_id, account.currency, request.holding).await?;
    let day = request.day;
    in_transaction(pool, "add holding", move |conn| {
        let valued = lock_valued(conn, user_id, account_id)?;
        admit_day(conn, &valued, day)?;
        let period_id = valued.current_period().id;
        let units = prepared.units.clone();
        let wanted = &prepared.instrument;
        let holding_id = match valued.listed(&wanted.symbol, &wanted.exchange) {
            Some(listed)
                if listed.currency == wanted.currency
                    && listed.quoted_in_pence == wanted.quoted_in_pence =>
            {
                listed.id
            }
            Some(listed) => {
                return invalid(format!(
                    "{} is already in this account, with its price in another currency. \
                     Change the units of that one, or remove it first.",
                    listed.symbol
                ));
            }
            None => insert_holding(conn, period_id, prepared, Utc::now().date_naive())?,
        };
        if units.is_zero() && cash.is_zero() {
            return Ok(());
        }
        holding::insert_change_conn(
            conn,
            NewHoldingChange {
                period_id,
                holding_id: Some(holding_id),
                day,
                kind: HoldingChangeKind::Buy,
                units,
                cash_amount: -cash,
                note: None,
                vest_id: None,
            },
        )?;
        Ok(())
    })
    .await
}

/// Record that units were bought, sold or corrected, or that the cash was.
pub async fn change(
    pool: &DbPool,
    user_id: Uuid,
    account_id: Uuid,
    request: HoldingChangeRequest,
) -> Result<(), ApiError> {
    in_transaction(pool, "change units", move |conn| {
        let valued = lock_valued(conn, user_id, account_id)?;
        let change = match request {
            HoldingChangeRequest::Buy(bought) => {
                moved_units(&valued, HoldingChangeKind::Buy, bought)?
            }
            HoldingChangeRequest::Sell(sold) => {
                moved_units(&valued, HoldingChangeKind::Sell, sold)?
            }
            HoldingChangeRequest::Correction {
                holding_id,
                units,
                day,
            } => {
                check_units(&units)?;
                let id = current_holding(&valued, holding_id)?;
                let difference = units - valued.units(id, as_of(day));
                if (valued.lowest_units_from(id, day) + &difference).is_negative() {
                    return invalid("More units than that were sold on a later day.");
                }
                new_change(
                    &valued,
                    Some(id),
                    day,
                    HoldingChangeKind::Correction,
                    difference,
                    BigDecimal::zero(),
                )
            }
            HoldingChangeRequest::Cash { cash, day } => {
                check_cash(&cash)?;
                let difference = cash - valued.cash(as_of(day));
                new_change(
                    &valued,
                    None,
                    day,
                    HoldingChangeKind::Cash,
                    BigDecimal::zero(),
                    difference,
                )
            }
        };
        admit_day(conn, &valued, change.day)?;
        // The total was already right.
        if change.units.is_zero() && change.cash_amount.is_zero() {
            return Ok(());
        }
        holding::insert_change_conn(conn, change)?;
        Ok(())
    })
    .await
}

fn new_change(
    valued: &ValuedAccount,
    holding_id: Option<Uuid>,
    day: NaiveDate,
    kind: HoldingChangeKind,
    units: BigDecimal,
    cash_amount: BigDecimal,
) -> NewHoldingChange {
    NewHoldingChange {
        period_id: valued.current_period().id,
        holding_id,
        day,
        kind,
        units,
        cash_amount,
        note: None,
        vest_id: None,
    }
}

fn moved_units(
    valued: &ValuedAccount,
    kind: HoldingChangeKind,
    moved: MoveRequest,
) -> Result<NewHoldingChange, ApiError> {
    check_some_units(&moved.units)?;
    let cash = moved.cash.unwrap_or_default();
    check_cash(&cash)?;
    let id = current_holding(valued, moved.holding_id)?;
    let (units, cash) = if kind == HoldingChangeKind::Sell {
        let most = valued.lowest_units_from(id, moved.day);
        if moved.units > most {
            return invalid(format!(
                "You held {} on that day. Enter that or less.",
                plain_string(&most)
            ));
        }
        (-moved.units, cash)
    } else {
        (moved.units, -cash)
    };
    Ok(new_change(valued, Some(id), moved.day, kind, units, cash))
}

/// A holding the account has now, not one from before an earlier switch.
pub(super) fn current_holding(valued: &ValuedAccount, id: Uuid) -> Result<Uuid, ApiError> {
    valued
        .holding(id)
        .filter(|holding| holding.period_id == valued.current_period().id)
        .map(|holding| holding.id)
        .ok_or_else(|| ApiError::NotFound("Holding not found".to_string()))
}

/// Take a holding out as if it had never been added, its changes included. Returns the
/// account it was in.
pub async fn remove_holding(
    pool: &DbPool,
    user_id: Uuid,
    holding_id: Uuid,
) -> Result<Uuid, ApiError> {
    in_transaction(pool, "remove holding", move |conn| {
        let (_, account_id) = holding::find_owned_conn(conn, user_id, holding_id)?;
        let valued = lock_valued(conn, user_id, account_id)?;
        let id = current_holding(&valued, holding_id)?;
        holding::delete_holding_conn(conn, id)?;
        Ok(account_id)
    })
    .await
}

/// Use a price typed by the user. Returns the account the holding is in.
pub async fn set_price(
    pool: &DbPool,
    prices: &PriceService,
    user_id: Uuid,
    holding_id: Uuid,
    price: BigDecimal,
) -> Result<Uuid, ApiError> {
    check_price(&price)?;
    let (holding, account_id) = in_transaction(pool, "find holding", move |conn| {
        holding::find_owned_conn(conn, user_id, holding_id)
    })
    .await?;
    prices
        .set_price(user_id, &holding.instrument(), &price)
        .await?;
    Ok(account_id)
}

/// Units, prices, cash and every dated change of an account.
pub async fn view(
    pool: &DbPool,
    user_id: Uuid,
    account_id: Uuid,
) -> Result<AccountHoldings, ApiError> {
    let account = owned_account(pool, user_id, account_id).await?;
    let balance = account::calculate_balance(pool, account_id).await?;
    in_transaction(pool, "account holdings", move |conn| {
        let has_price_key = !market_price::list_keys_conn(conn, user_id)?.is_empty();
        let synced_from = holding::synced_from_conn(conn, account_id)?;
        let Some(valued) = unit_value::load_account_conn(conn, account_id, Prices::Latest)? else {
            return Ok(AccountHoldings {
                method: ValueMethod::Ledger,
                currency: account.currency,
                total: money_string(&balance),
                cash: money_string(&BigDecimal::zero()),
                holdings: Vec::new(),
                changes: Vec::new(),
                vests: Vec::new(),
                has_price_key,
                synced_from,
            });
        };
        let errors: HashMap<(String, String), String> =
            market_price::list_checks_conn(conn, user_id)?
                .into_iter()
                .filter_map(|check| Some(((check.symbol, check.exchange), check.error?)))
                .collect();
        let today = Utc::now().date_naive();
        let by_units = valued.is_units();
        let holdings = valued
            .held()
            .into_iter()
            .map(|held| {
                let holding = held.holding;
                HoldingResponse {
                    id: holding.id,
                    symbol: holding.symbol.clone(),
                    exchange: holding.exchange.clone(),
                    name: holding.name.clone(),
                    kind: holding.kind,
                    units: plain_string(&held.units),
                    price: plain_string(&held.unit_price),
                    price_currency: holding.currency,
                    price_day: held.price.day,
                    price_source: held.price.source,
                    price_old: unit_value::is_old_price(holding.kind, held.price, today),
                    price_error: errors
                        .get(&(holding.symbol.clone(), holding.exchange.clone()))
                        .cloned(),
                    value: money_string(&held.value),
                    average_price: holding.average_price.as_ref().map(plain_string),
                }
            })
            .collect();
        let changes = valued
            .changes()
            .iter()
            .rev()
            .map(|change| {
                let holding = change.holding_id.and_then(|id| valued.holding(id));
                HoldingChangeResponse {
                    id: change.id,
                    holding_id: change.holding_id,
                    symbol: holding.map(|h| h.symbol.clone()),
                    name: holding.map(|h| h.name.clone()),
                    day: change.day,
                    kind: change.kind,
                    units: plain_string(&change.units),
                    cash_amount: money_string(&change.cash_amount),
                    note: change.note.clone(),
                }
            })
            .collect();
        // An account that left units x price has no schedule any more.
        let vests = valued
            .vests()
            .iter()
            .filter(|_| by_units)
            .map(|vest| vest_service::response(&valued, vest, today))
            .collect();
        let cash = if by_units {
            valued.cash(None)
        } else {
            BigDecimal::zero()
        };
        Ok(AccountHoldings {
            method: valued.current_period().method,
            currency: account.currency,
            total: money_string(&valued.current()),
            cash: money_string(&cash),
            holdings,
            changes,
            vests,
            has_price_key,
            synced_from,
        })
    })
    .await
}

/// The account's value at the end of each day, for the chart. Starts on the first day
/// anything is known, so a new account doesn't begin with a row of zeros.
pub async fn value_history(
    pool: &DbPool,
    user_id: Uuid,
    account_id: Uuid,
    days: Option<u16>,
) -> Result<ValueHistory, ApiError> {
    let days = days.unwrap_or(DEFAULT_HISTORY_DAYS);
    if !(1..=MAX_HISTORY_DAYS).contains(&days) {
        return invalid(format!("Ask for 1 to {MAX_HISTORY_DAYS} days."));
    }
    let account = owned_account(pool, user_id, account_id).await?;
    in_transaction(pool, "value history", move |conn| {
        let valued = unit_value::load_account_conn(conn, account_id, Prices::All)?
            .ok_or_else(|| ApiError::NotFound("This account was never valued by units".into()))?;
        let today = Utc::now().date_naive();
        let from = valued.first_day().max(today - Days::new(days.into()));
        let points = from
            .iter_days()
            .take_while(|day| *day <= today)
            .map(|day| ValuePoint {
                day,
                // Today's point is the balance shown beside the chart.
                value: money_string(&if day == today {
                    valued.current()
                } else {
                    valued.value_on(day)
                }),
            })
            .collect();
        Ok(ValueHistory {
            currency: account.currency,
            points,
        })
    })
    .await
}
