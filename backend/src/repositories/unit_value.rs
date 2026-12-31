//! The value of investment accounts held as units x market price (#418).
//!
//! This is the only place that works it out. Every balance is read through
//! [`super::account`], which asks here, so the accounts list, the summary, net worth and
//! the account page cannot disagree.
//!
//! An account's value on a day follows the method in force that day:
//!
//! - no period, or before the first: the sum of its transactions;
//! - `LEDGER`: the opening balance taken over from the units, plus later transactions;
//! - `UNITS`: units held x latest price, converted at the holding's stored rate, plus cash.
//!   Cash is the sum of the cash changes and of the transactions since the period began.
//!
//! No price or rate is fetched here, so a source that is down never changes a balance.

use std::collections::{HashMap, hash_map::Entry};

use bigdecimal::{BigDecimal, RoundingMode, Zero};
use chrono::{Days, NaiveDate, Utc};
use diesel::prelude::*;
use diesel::sql_types::{Array, Date, Nullable, Numeric, Uuid as DieselUuid};
use uuid::Uuid;

use crate::errors::ApiError;
use crate::models::holding::{Holding, HoldingChange, MarketPrice, ValuePeriod};
use crate::models::vest::Vest;
use crate::repositories::{analytics::AccountDailyTotal, vest};
use crate::schema::{
    account_value_periods, accounts, holding_changes, holdings, market_prices, transactions,
};
use crate::types::{HoldingKind, PriceSourceType, ValueMethod};

/// Which accounts to load.
#[derive(Debug, Clone, Copy)]
pub enum Scope {
    User(Uuid),
    Account(Uuid),
}

/// How many of the stored prices to load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prices {
    /// Enough for today's value.
    Latest,
    /// Needed for the value on an earlier day.
    All,
}

/// An account's balance, and what the lists say about where it comes from.
#[derive(Debug, Clone)]
pub struct AccountValue {
    pub balance: BigDecimal,
    pub method: ValueMethod,
    /// The day the account was first valued by units; from then on its history cannot be
    /// rebuilt from transactions.
    pub valued_since: Option<NaiveDate>,
    /// Day of the oldest price behind the balance.
    pub price_day: Option<NaiveDate>,
    pub price_old: bool,
}

impl AccountValue {
    /// An account that is worth the sum of its transactions.
    pub fn ledger(balance: BigDecimal) -> Self {
        Self {
            balance,
            method: ValueMethod::Ledger,
            valued_since: None,
            price_day: None,
            price_old: false,
        }
    }
}

/// Whether a newer price should have arrived by `today`: after a long weekend for stocks
/// and funds, after two days for coins, which trade every day.
pub fn is_old(kind: HoldingKind, price_day: NaiveDate, today: NaiveDate) -> bool {
    let limit = match kind {
        HoldingKind::Stock | HoldingKind::Fund => 4,
        HoldingKind::Crypto => 2,
    };
    (today - price_day).num_days() > limit
}

/// Whether a price should be marked as old. The average cost always is: it says nothing
/// about the market.
pub fn is_old_price(kind: HoldingKind, price: &MarketPrice, today: NaiveDate) -> bool {
    price.source == PriceSourceType::Cost || is_old(kind, price.day, today)
}

/// What some units are worth in the account's currency, to the cent.
pub fn units_value(units: &BigDecimal, price: &BigDecimal, rate: &BigDecimal) -> BigDecimal {
    (units * price * rate).with_scale_round(2, RoundingMode::HalfUp)
}

/// Transactions of one account and day, by the period they fall in.
#[derive(Debug, QueryableByName)]
struct Flow {
    #[diesel(sql_type = DieselUuid)]
    account_id: Uuid,
    #[diesel(sql_type = Nullable<DieselUuid>)]
    period_id: Option<Uuid>,
    #[diesel(sql_type = Date)]
    day: NaiveDate,
    #[diesel(sql_type = Numeric)]
    total: BigDecimal,
}

/// Units of one holding on a day, priced.
#[derive(Debug, Clone)]
pub struct PricedHolding<'a> {
    pub holding: &'a Holding,
    pub units: BigDecimal,
    pub price: &'a MarketPrice,
    /// One unit, in the holding's currency.
    pub unit_price: BigDecimal,
    pub value: BigDecimal,
}

/// An account that is, or once was, valued by units.
#[derive(Debug)]
pub struct ValuedAccount {
    pub account_id: Uuid,
    first_period: ValuePeriod,
    /// Oldest first.
    later_periods: Vec<ValuePeriod>,
    holdings: Vec<Holding>,
    changes: Vec<HoldingChange>,
    /// Those of the current period still to be answered, soonest first.
    vests: Vec<Vest>,
    /// By symbol and exchange, oldest first.
    prices: HashMap<(String, String), Vec<MarketPrice>>,
    flows: Vec<Flow>,
}

impl ValuedAccount {
    /// The period in force now.
    pub fn current_period(&self) -> &ValuePeriod {
        self.later_periods.last().unwrap_or(&self.first_period)
    }

    pub fn first_period(&self) -> &ValuePeriod {
        &self.first_period
    }

    pub fn is_units(&self) -> bool {
        self.current_period().method == ValueMethod::Units
    }

    /// Whether the account had transactions before it was valued by units.
    pub fn has_ledger_history(&self) -> bool {
        self.flows.iter().any(|flow| flow.period_id.is_none())
    }

    /// Every change of units or cash, in every period.
    pub fn changes(&self) -> &[HoldingChange] {
        &self.changes
    }

    /// Units that arrive later. They are in no value here.
    pub fn vests(&self) -> &[Vest] {
        &self.vests
    }

    /// The holding of the current period with this symbol, whether or not units are left.
    pub fn listed(&self, symbol: &str, exchange: &str) -> Option<&Holding> {
        self.holdings
            .iter()
            .filter(|h| h.period_id == self.current_period().id)
            .find(|h| h.symbol == symbol && h.exchange == exchange)
    }

    /// The holdings of the current period, sold ones included.
    pub fn current_holdings(&self) -> impl Iterator<Item = &Holding> {
        let period = self.current_period().id;
        self.holdings.iter().filter(move |h| h.period_id == period)
    }

    /// The fewest units of a holding on any day from `day` on.
    pub fn lowest_units_from(&self, holding_id: Uuid, day: NaiveDate) -> BigDecimal {
        let mut running = self.units(holding_id, Some(day));
        let mut lowest = running.clone();
        // Changes are loaded in the order of their days.
        for change in &self.changes {
            if change.holding_id == Some(holding_id) && change.day > day {
                running += &change.units;
                lowest = lowest.min(running.clone());
            }
        }
        lowest
    }

    /// The first day anything is known about the account.
    pub fn first_day(&self) -> NaiveDate {
        self.flows
            .iter()
            .map(|flow| flow.day)
            .fold(self.first_period().starts_on, NaiveDate::min)
    }

    pub fn holding(&self, id: Uuid) -> Option<&Holding> {
        self.holdings.iter().find(|h| h.id == id)
    }

    /// Units of a holding up to and including `day`, or all of them.
    pub fn units(&self, holding_id: Uuid, day: Option<NaiveDate>) -> BigDecimal {
        self.changes
            .iter()
            .filter(|c| c.holding_id == Some(holding_id) && until(c.day, day))
            .map(|c| &c.units)
            .sum()
    }

    /// Cash of the current period up to and including `day`, or all of it.
    pub fn cash(&self, day: Option<NaiveDate>) -> BigDecimal {
        self.cash_in(self.current_period(), day)
    }

    /// What the account holds now, largest value first. Includes what it has no units of
    /// yet, until those vest; not what was sold.
    pub fn held(&self) -> Vec<PricedHolding<'_>> {
        let period = self.current_period();
        let mut held = self.held_in(period, None);
        let awaited = self.holdings.iter().filter(|h| {
            h.period_id == period.id
                && self.units(h.id, None).is_zero()
                && (self.vests.iter().any(|v| v.holding_id == h.id)
                    || !self.changes.iter().any(|c| c.holding_id == Some(h.id)))
        });
        held.extend(awaited.filter_map(|h| self.priced(h, BigDecimal::zero(), None)));
        held.sort_by(|a, b| {
            b.value
                .cmp(&a.value)
                .then_with(|| a.holding.symbol.cmp(&b.holding.symbol))
        });
        held
    }

    /// Today's value. Counts transactions dated later too, as every balance does.
    pub fn current(&self) -> BigDecimal {
        self.value_in(self.current_period(), None)
    }

    /// The value at the end of `day`.
    pub fn value_on(&self, day: NaiveDate) -> BigDecimal {
        let mut newest_first = self.later_periods.iter().rev().chain([&self.first_period]);
        match newest_first.find(|p| p.starts_on <= day) {
            Some(period) => self.value_in(period, Some(day)),
            None => self.transactions(None, Some(day)),
        }
    }

    pub fn summary(&self) -> AccountValue {
        let today = Utc::now().date_naive();
        let held = self.held_in(self.current_period(), None);
        AccountValue {
            balance: self.current(),
            method: self.current_period().method,
            valued_since: Some(self.first_period().starts_on),
            price_day: held.iter().map(|h| h.price.day).min(),
            price_old: held
                .iter()
                .any(|h| is_old_price(h.holding.kind, h.price, today)),
        }
    }

    /// This account's values at `points` as daily totals, the form in which net worth
    /// history reads every other account: subtracting the later ones from today's balance
    /// gives the value at each point.
    pub fn as_daily_totals(&self, points: &[NaiveDate]) -> Vec<AccountDailyTotal> {
        let mut rows = Vec::with_capacity(points.len());
        let mut previous: Option<BigDecimal> = None;
        let row = |day, total| AccountDailyTotal {
            account_id: self.account_id,
            day,
            total,
        };
        for &day in points {
            let value = self.value_on(day);
            if let Some(previous) = previous {
                rows.push(row(day, &value - previous));
            }
            previous = Some(value);
        }
        if let (Some(last), Some(value)) = (points.last(), previous) {
            rows.push(row(*last + Days::new(1), self.current() - value));
        }
        rows
    }

    fn value_in(&self, period: &ValuePeriod, day: Option<NaiveDate>) -> BigDecimal {
        match period.method {
            ValueMethod::Ledger => {
                &period.opening_balance + self.transactions(Some(period.id), day)
            }
            ValueMethod::Units => {
                let held: BigDecimal = self.held_in(period, day).into_iter().map(|h| h.value).sum();
                held + self.cash_in(period, day)
            }
        }
    }

    fn cash_in(&self, period: &ValuePeriod, day: Option<NaiveDate>) -> BigDecimal {
        let changes: BigDecimal = self
            .changes
            .iter()
            .filter(|c| c.period_id == period.id && until(c.day, day))
            .map(|c| &c.cash_amount)
            .sum();
        changes + self.transactions(Some(period.id), day)
    }

    fn transactions(&self, period: Option<Uuid>, day: Option<NaiveDate>) -> BigDecimal {
        self.flows
            .iter()
            .filter(|f| f.period_id == period && until(f.day, day))
            .map(|f| &f.total)
            .sum()
    }

    fn held_in(&self, period: &ValuePeriod, day: Option<NaiveDate>) -> Vec<PricedHolding<'_>> {
        self.holdings
            .iter()
            .filter(|h| h.period_id == period.id)
            .filter_map(|holding| {
                let units = self.units(holding.id, day);
                if units.is_zero() {
                    return None;
                }
                self.priced(holding, units, day)
            })
            .collect()
    }

    fn priced<'a>(
        &'a self,
        holding: &'a Holding,
        units: BigDecimal,
        day: Option<NaiveDate>,
    ) -> Option<PricedHolding<'a>> {
        let Some(price) = self.price(holding, day) else {
            // A holding is only ever added together with a price.
            tracing::error!("Holding {} has no price", holding.id);
            return None;
        };
        let unit_price = holding.instrument().unit_price(&price.price);
        let value = units_value(&units, &unit_price, &holding.rate);
        Some(PricedHolding {
            holding,
            units,
            price,
            unit_price,
            value,
        })
    }

    /// The latest price on or before `day`. Units held before the first price we have are
    /// valued at that first price, never at nothing.
    fn price(&self, holding: &Holding, day: Option<NaiveDate>) -> Option<&MarketPrice> {
        let prices = self
            .prices
            .get(&(holding.symbol.clone(), holding.exchange.clone()))?;
        prices
            .iter()
            .rev()
            .find(|p| until(p.day, day))
            .or_else(|| prices.first())
    }
}

fn until(day: NaiveDate, limit: Option<NaiveDate>) -> bool {
    limit.is_none_or(|limit| day <= limit)
}

/// Load the accounts of `scope` that are or were valued by units. The others are absent:
/// their balance is the sum of their transactions.
pub fn load_conn(
    conn: &mut PgConnection,
    scope: Scope,
    prices: Prices,
) -> Result<Vec<ValuedAccount>, ApiError> {
    let mut query = account_value_periods::table
        .inner_join(accounts::table)
        .order((
            account_value_periods::starts_on,
            account_value_periods::created_at,
        ))
        .select((ValuePeriod::as_select(), accounts::user_id))
        .into_boxed();
    query = match scope {
        Scope::User(id) => query.filter(accounts::user_id.eq(id)),
        Scope::Account(id) => query.filter(accounts::id.eq(id)),
    };
    let periods: Vec<(ValuePeriod, Uuid)> = query.load(conn)?;
    let Some(user_id) = periods.first().map(|(_, user_id)| *user_id) else {
        return Ok(Vec::new());
    };

    let mut valued: HashMap<Uuid, ValuedAccount> = HashMap::new();
    let mut account_of: HashMap<Uuid, Uuid> = HashMap::new();
    for (period, _) in periods {
        account_of.insert(period.id, period.account_id);
        match valued.entry(period.account_id) {
            Entry::Occupied(mut account) => account.get_mut().later_periods.push(period),
            Entry::Vacant(slot) => {
                slot.insert(ValuedAccount {
                    account_id: period.account_id,
                    first_period: period,
                    later_periods: Vec::new(),
                    holdings: Vec::new(),
                    changes: Vec::new(),
                    vests: Vec::new(),
                    prices: HashMap::new(),
                    flows: Vec::new(),
                });
            }
        }
    }
    let period_ids: Vec<Uuid> = account_of.keys().copied().collect();
    let account_ids: Vec<Uuid> = valued.keys().copied().collect();

    let all_holdings = holdings::table
        .filter(holdings::period_id.eq_any(&period_ids))
        .order((holdings::created_at, holdings::symbol))
        .select(Holding::as_select())
        .load(conn)?;
    let all_changes = holding_changes::table
        .filter(holding_changes::period_id.eq_any(&period_ids))
        .order((holding_changes::day, holding_changes::created_at))
        .select(HoldingChange::as_select())
        .load(conn)?;

    let symbols: Vec<&str> = all_holdings.iter().map(|h| h.symbol.as_str()).collect();
    let stored = market_prices::table
        .filter(market_prices::user_id.eq(user_id))
        .filter(market_prices::symbol.eq_any(symbols))
        .select(MarketPrice::as_select());
    let mut stored: Vec<MarketPrice> = match prices {
        Prices::All => stored.load(conn)?,
        Prices::Latest => stored
            .distinct_on((market_prices::symbol, market_prices::exchange))
            .order((
                market_prices::symbol,
                market_prices::exchange,
                market_prices::day.desc(),
            ))
            .load(conn)?,
    };
    stored.sort_by_key(|p| p.day);
    let mut by_symbol: HashMap<(String, String), Vec<MarketPrice>> = HashMap::new();
    for price in stored {
        by_symbol
            .entry((price.symbol.clone(), price.exchange.clone()))
            .or_default()
            .push(price);
    }

    // On the day a period starts, only what was entered after the switch belongs to it: the
    // starting cash or the opening balance already holds the rest.
    let flows: Vec<Flow> = diesel::sql_query(
        "SELECT t.account_id, p.id AS period_id, d.day, SUM(t.amount) AS total \
         FROM transactions t \
         CROSS JOIN LATERAL (SELECT (t.date AT TIME ZONE 'UTC')::date AS day) d \
         LEFT JOIN LATERAL ( \
             SELECT v.id FROM account_value_periods v \
             WHERE v.account_id = t.account_id \
               AND (v.starts_on < d.day \
                    OR (v.starts_on = d.day AND t.created_at > v.created_at)) \
             ORDER BY v.starts_on DESC, v.created_at DESC LIMIT 1 \
         ) p ON TRUE \
         WHERE t.account_id = ANY($1) AND t.is_deleted = false \
         GROUP BY 1, 2, 3",
    )
    .bind::<Array<DieselUuid>, _>(account_ids)
    .load(conn)?;

    let holding_ids: Vec<Uuid> = all_holdings.iter().map(|h| h.id).collect();
    let mut vests_of: HashMap<Uuid, Vec<Vest>> = HashMap::new();
    for vest in vest::scheduled_conn(conn, &holding_ids)? {
        vests_of.entry(vest.holding_id).or_default().push(vest);
    }

    for holding in all_holdings {
        let account = valued
            .get_mut(&account_of[&holding.period_id])
            .ok_or(ApiError::Internal)?;
        let key = (holding.symbol.clone(), holding.exchange.clone());
        if let Some(prices) = by_symbol.get(&key) {
            account.prices.insert(key, prices.clone());
        }
        if holding.period_id == account.current_period().id {
            account
                .vests
                .extend(vests_of.remove(&holding.id).unwrap_or_default());
            account
                .vests
                .sort_by_key(|vest| (vest.day, vest.created_at));
        }
        account.holdings.push(holding);
    }
    for change in all_changes {
        if let Some(account) = valued.get_mut(&account_of[&change.period_id]) {
            account.changes.push(change);
        }
    }
    for flow in flows {
        if let Some(account) = valued.get_mut(&flow.account_id) {
            account.flows.push(flow);
        }
    }
    Ok(valued.into_values().collect())
}

/// [`load_conn`] for one account; `None` when it was never valued by units.
pub fn load_account_conn(
    conn: &mut PgConnection,
    account_id: Uuid,
    prices: Prices,
) -> Result<Option<ValuedAccount>, ApiError> {
    Ok(load_conn(conn, Scope::Account(account_id), prices)?.pop())
}

/// The value of every account in `scope`. Accounts without transactions or units are
/// absent, and worth nothing.
pub fn values_conn(
    conn: &mut PgConnection,
    scope: Scope,
) -> Result<HashMap<Uuid, AccountValue>, ApiError> {
    use diesel::dsl::sum;

    let mut query = transactions::table
        .inner_join(accounts::table.on(accounts::id.eq(transactions::account_id)))
        .filter(transactions::is_deleted.eq(false))
        .group_by(transactions::account_id)
        .select((transactions::account_id, sum(transactions::amount)))
        .into_boxed();
    query = match scope {
        Scope::User(id) => query.filter(accounts::user_id.eq(id)),
        Scope::Account(id) => query.filter(accounts::id.eq(id)),
    };
    let sums: Vec<(Uuid, Option<BigDecimal>)> = query.load(conn)?;

    let mut values: HashMap<Uuid, AccountValue> = sums
        .into_iter()
        .map(|(id, total)| (id, AccountValue::ledger(total.unwrap_or_default())))
        .collect();
    for account in load_conn(conn, scope, Prices::Latest)? {
        values.insert(account.account_id, account.summary());
    }
    Ok(values)
}
