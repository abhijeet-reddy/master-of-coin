//! Investment accounts valued by units x market price (#418).

use bigdecimal::BigDecimal;
use chrono::{DateTime, NaiveDate, Utc};
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::vest::VestResponse;
use crate::schema::{
    account_value_periods, holding_changes, holdings, market_prices, price_checks,
    price_source_keys,
};
use crate::types::{
    CurrencyCode, HoldingChangeKind, HoldingKind, InvestmentProviderType, PriceSourceType,
    ValueMethod,
};
use crate::utils::decimal::{deserialize_money, deserialize_money_opt};

/// How an account is valued from a day on.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = account_value_periods)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct ValuePeriod {
    pub id: Uuid,
    pub account_id: Uuid,
    pub method: ValueMethod,
    pub starts_on: NaiveDate,
    pub opening_balance: BigDecimal,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = account_value_periods)]
pub struct NewValuePeriod {
    pub account_id: Uuid,
    pub method: ValueMethod,
    pub starts_on: NaiveDate,
    pub opening_balance: BigDecimal,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = holdings)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct Holding {
    pub id: Uuid,
    pub period_id: Uuid,
    pub symbol: String,
    pub exchange: String,
    pub name: String,
    pub kind: HoldingKind,
    pub currency: CurrencyCode,
    pub quoted_in_pence: bool,
    pub rate: BigDecimal,
    pub rate_day: NaiveDate,
    pub created_at: DateTime<Utc>,
    /// What one unit cost on average, when a provider reports it.
    pub average_price: Option<BigDecimal>,
}

impl Holding {
    pub fn instrument(&self) -> Instrument {
        Instrument {
            symbol: self.symbol.clone(),
            exchange: self.exchange.clone(),
            name: self.name.clone(),
            kind: self.kind,
            currency: self.currency,
            quoted_in_pence: self.quoted_in_pence,
        }
    }
}

#[derive(Debug, Insertable)]
#[diesel(table_name = holdings)]
pub struct NewHolding {
    pub period_id: Uuid,
    pub symbol: String,
    pub exchange: String,
    pub name: String,
    pub kind: HoldingKind,
    pub currency: CurrencyCode,
    pub quoted_in_pence: bool,
    pub rate: BigDecimal,
    pub rate_day: NaiveDate,
    pub average_price: Option<BigDecimal>,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = holding_changes)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct HoldingChange {
    pub id: Uuid,
    pub period_id: Uuid,
    pub holding_id: Option<Uuid>,
    pub day: NaiveDate,
    pub kind: HoldingChangeKind,
    pub units: BigDecimal,
    pub cash_amount: BigDecimal,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
    pub vest_id: Option<Uuid>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = holding_changes)]
pub struct NewHoldingChange {
    pub period_id: Uuid,
    pub holding_id: Option<Uuid>,
    pub day: NaiveDate,
    pub kind: HoldingChangeKind,
    pub units: BigDecimal,
    pub cash_amount: BigDecimal,
    pub note: Option<String>,
    pub vest_id: Option<Uuid>,
}

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = market_prices)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct MarketPrice {
    pub user_id: Uuid,
    pub symbol: String,
    pub exchange: String,
    pub day: NaiveDate,
    pub price: BigDecimal,
    pub source: PriceSourceType,
}

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = price_checks)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct PriceCheck {
    pub user_id: Uuid,
    pub symbol: String,
    pub exchange: String,
    pub checked_at: DateTime<Utc>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = price_source_keys)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct PriceSourceKey {
    pub user_id: Uuid,
    pub source: PriceSourceType,
    pub encrypted_key: String,
    pub created_at: DateTime<Utc>,
}

/// Something with a market price: a stock, a fund or a coin on one exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instrument {
    pub symbol: String,
    /// The price source's exchange code: `US`, `LSE`, `CC` for coins.
    pub exchange: String,
    pub name: String,
    pub kind: HoldingKind,
    pub currency: CurrencyCode,
    pub quoted_in_pence: bool,
}

/// Pence in a pound.
const PENCE: i64 = 100;

impl Instrument {
    /// A quoted price, in `currency`.
    pub fn unit_price(&self, quoted: &BigDecimal) -> BigDecimal {
        if self.quoted_in_pence {
            (quoted / BigDecimal::from(PENCE)).normalized()
        } else {
            quoted.normalized()
        }
    }

    /// A price in `currency`, the way the market would quote it.
    pub fn quote(&self, price: &BigDecimal) -> BigDecimal {
        if self.quoted_in_pence {
            price * BigDecimal::from(PENCE)
        } else {
            price.clone()
        }
    }
}

// Requests

/// An instrument as the search returned it.
#[derive(Debug, Clone, Deserialize)]
pub struct InstrumentRequest {
    pub symbol: String,
    pub exchange: String,
    #[serde(default)]
    pub name: Option<String>,
    pub kind: HoldingKind,
    /// A supported currency, or `GBX` for a price quoted in pence.
    pub price_currency: String,
}

/// Units of an instrument that an account holds.
#[derive(Debug, Clone, Deserialize)]
pub struct HoldingRequest {
    #[serde(flatten)]
    pub instrument: InstrumentRequest,
    #[serde(deserialize_with = "deserialize_money")]
    pub units: BigDecimal,
    /// Typed by hand; needed only when no market price can be fetched.
    #[serde(default, deserialize_with = "deserialize_money_opt")]
    pub price: Option<BigDecimal>,
}

/// What an account holds when it starts being valued by units.
#[derive(Debug, Clone, Deserialize)]
pub struct StartUnitsRequest {
    #[serde(default, deserialize_with = "deserialize_money_opt")]
    pub cash: Option<BigDecimal>,
    #[serde(default)]
    pub holdings: Vec<HoldingRequest>,
}

/// `PUT /accounts/:id/value-method`. `units` is read only for the UNITS method.
#[derive(Debug, Deserialize)]
pub struct SetValueMethodRequest {
    pub method: ValueMethod,
    #[serde(default)]
    pub units: Option<StartUnitsRequest>,
}

/// `POST /accounts/:id/holdings`: units of something the account may not hold yet.
#[derive(Debug, Deserialize)]
pub struct AddHoldingRequest {
    #[serde(flatten)]
    pub holding: HoldingRequest,
    pub day: NaiveDate,
    /// Paid from the account's cash. Absent when the money came from elsewhere.
    #[serde(default, deserialize_with = "deserialize_money_opt")]
    pub cash: Option<BigDecimal>,
}

/// `POST /accounts/:id/holding-changes`
#[derive(Debug, Deserialize)]
#[serde(tag = "kind")]
pub enum HoldingChangeRequest {
    #[serde(rename = "BUY")]
    Buy(MoveRequest),
    #[serde(rename = "SELL")]
    Sell(MoveRequest),
    /// `units` is the new total on that day.
    #[serde(rename = "CORRECTION")]
    Correction {
        holding_id: Uuid,
        #[serde(deserialize_with = "deserialize_money")]
        units: BigDecimal,
        day: NaiveDate,
    },
    /// `cash` is the new total on that day.
    #[serde(rename = "CASH")]
    Cash {
        #[serde(deserialize_with = "deserialize_money")]
        cash: BigDecimal,
        day: NaiveDate,
    },
}

#[derive(Debug, Deserialize)]
pub struct MoveRequest {
    pub holding_id: Uuid,
    #[serde(deserialize_with = "deserialize_money")]
    pub units: BigDecimal,
    pub day: NaiveDate,
    /// What it cost or brought in, when that went through the account's cash.
    #[serde(default, deserialize_with = "deserialize_money_opt")]
    pub cash: Option<BigDecimal>,
}

/// `PUT /holdings/:id/price`
#[derive(Debug, Deserialize)]
pub struct SetPriceRequest {
    #[serde(deserialize_with = "deserialize_money")]
    pub price: BigDecimal,
}

/// `PUT /price-sources/:source`
#[derive(Debug, Deserialize)]
pub struct SetPriceKeyRequest {
    pub api_key: String,
}

// Responses. Units and money are decimal strings.

#[derive(Debug, Serialize)]
pub struct HoldingResponse {
    pub id: Uuid,
    pub symbol: String,
    pub exchange: String,
    pub name: String,
    pub kind: HoldingKind,
    pub units: String,
    pub price: String,
    pub price_currency: CurrencyCode,
    pub price_day: NaiveDate,
    pub price_source: PriceSourceType,
    /// No newer price arrived when one was expected.
    pub price_old: bool,
    /// Why the last fetch failed.
    pub price_error: Option<String>,
    /// In the account's currency.
    pub value: String,
    /// What one unit cost on average, in `price_currency`, when a provider reports it.
    pub average_price: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct HoldingChangeResponse {
    pub id: Uuid,
    pub holding_id: Option<Uuid>,
    pub symbol: Option<String>,
    pub name: Option<String>,
    pub day: NaiveDate,
    pub kind: HoldingChangeKind,
    pub units: String,
    pub cash_amount: String,
    pub note: Option<String>,
}

/// `GET /accounts/:id/holdings`
#[derive(Debug, Serialize)]
pub struct AccountHoldings {
    pub method: ValueMethod,
    pub currency: CurrencyCode,
    pub total: String,
    pub cash: String,
    pub holdings: Vec<HoldingResponse>,
    /// Newest first, those before an earlier switch of the method included.
    pub changes: Vec<HoldingChangeResponse>,
    /// Units still to arrive, soonest first. In neither `total` nor any balance.
    pub vests: Vec<VestResponse>,
    /// Whether prices can be fetched at all.
    pub has_price_key: bool,
    /// The provider the units are read from. They can't be changed by hand then.
    pub synced_from: Option<InvestmentProviderType>,
}

#[derive(Debug, Serialize)]
pub struct ValuePoint {
    pub day: NaiveDate,
    pub value: String,
}

/// One instrument the search offers.
#[derive(Debug, Clone, Serialize)]
pub struct InstrumentMatch {
    pub symbol: String,
    pub exchange: String,
    pub name: String,
    pub kind: HoldingKind,
    pub price_currency: String,
}

/// `GET /instruments/search`
#[derive(Debug, Serialize)]
pub struct InstrumentSearch {
    pub matches: Vec<InstrumentMatch>,
    /// What was typed, read as a symbol. Usable without a search.
    pub typed: Vec<InstrumentMatch>,
    /// Why there are no matches, when the search could not run.
    pub note: Option<String>,
}

/// `GET /instruments/price`: the latest price, or why there is none.
#[derive(Debug, Serialize)]
pub struct InstrumentPrice {
    pub price: Option<String>,
    pub price_currency: CurrencyCode,
    pub day: Option<NaiveDate>,
    pub source: Option<PriceSourceType>,
    pub problem: Option<String>,
}

/// Query of `GET /instruments/search`.
#[derive(Debug, Deserialize)]
pub struct InstrumentSearchQuery {
    pub q: String,
}

/// `GET /instruments/value`: what the account form's figures add up to.
#[derive(Debug, Serialize)]
pub struct ValuePreview {
    /// The units, in the account's currency.
    pub value: String,
    /// The units and the cash.
    pub total: String,
}

/// Query of `GET /instruments/value`. `price` is for one unit, in `price_currency`.
#[derive(Debug, Deserialize)]
pub struct ValuePreviewQuery {
    pub units: BigDecimal,
    pub price: BigDecimal,
    pub price_currency: CurrencyCode,
    #[serde(default)]
    pub cash: Option<BigDecimal>,
    /// The account's currency.
    pub currency: CurrencyCode,
}

/// Query of `GET /accounts/:id/value-history`.
#[derive(Debug, Deserialize)]
pub struct ValueHistoryQuery {
    /// How many days back.
    pub days: Option<u16>,
}

/// `GET /accounts/:id/value-history`: one point a day, the last one today.
#[derive(Debug, Serialize)]
pub struct ValueHistory {
    pub currency: CurrencyCode,
    pub points: Vec<ValuePoint>,
}

/// `GET /price-sources`. Never the key itself.
#[derive(Debug, Serialize)]
pub struct PriceSourceResponse {
    pub source: PriceSourceType,
    pub name: &'static str,
    pub has_key: bool,
    pub added_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PriceRefreshStatus {
    Updated,
    /// The latest closing price is already stored.
    UpToDate,
    Failed,
    /// There is no key for a price source, so prices are typed.
    ByHand,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolRefresh {
    pub symbol: String,
    pub exchange: String,
    pub name: String,
    pub status: PriceRefreshStatus,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PriceRefreshSummary {
    pub updated: usize,
    pub up_to_date: usize,
    pub failed: usize,
    pub by_hand: usize,
}

/// The result of a PRICE_REFRESH job and of the Refresh button.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PriceRefreshReport {
    pub summary: PriceRefreshSummary,
    pub symbols: Vec<SymbolRefresh>,
    /// Currencies there was no new exchange rate for. Their last one is still used.
    pub stale_rates: Vec<CurrencyCode>,
}

impl PriceRefreshReport {
    pub fn of(symbols: Vec<SymbolRefresh>, stale_rates: Vec<CurrencyCode>) -> Self {
        let count = |status| symbols.iter().filter(|s| s.status == status).count();
        Self {
            summary: PriceRefreshSummary {
                updated: count(PriceRefreshStatus::Updated),
                up_to_date: count(PriceRefreshStatus::UpToDate),
                failed: count(PriceRefreshStatus::Failed),
                by_hand: count(PriceRefreshStatus::ByHand),
            },
            symbols,
            stale_rates,
        }
    }
}
