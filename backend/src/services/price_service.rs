//! When market prices are fetched, and what is kept (#418).
//!
//! Prices are stored per user, so a source that is down never changes a balance: the last
//! price stays. A refresh asks for each symbol at most once a day, because the free plans
//! allow only about 20 calls.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bigdecimal::BigDecimal;
use chrono::{DateTime, Datelike, Days, Duration, NaiveDate, Utc, Weekday};
use diesel::RunQueryDsl;
use serde_json::json;
use uuid::Uuid;

use crate::{
    AppState, DbPool,
    errors::ApiError,
    models::background_job::NewBackgroundJob,
    models::holding::{
        Instrument, InstrumentMatch, InstrumentPrice, InstrumentRequest, InstrumentSearch,
        MarketPrice, PriceRefreshReport, PriceRefreshStatus, PriceSourceResponse, SymbolRefresh,
        ValuePreview, ValuePreviewQuery,
    },
    repositories::{
        account, holding, in_transaction, market_price,
        unit_value::{self, Prices, Scope},
    },
    schema::background_jobs,
    services::{
        exchange_rate_service::ExchangeRateProvider,
        price_source::{
            CRYPTO_EXCHANGE, DailyClose, PriceSource, PriceSourceError, PriceSources, US_EXCHANGE,
            eodhd::PENCE,
        },
    },
    types::{CurrencyCode, HoldingKind, JobStatus, JobType, PriceSourceType},
    utils::{
        decimal::{money_string, plain_string},
        encryption,
    },
};

/// How far back the first fetch of a symbol goes, so the chart starts full. The free EODHD
/// plan has one year.
const HISTORY_DAYS: u64 = 365;
/// A symbol that was just asked for is left alone this long, even when its latest price
/// is not from the last trading day: there may simply be none, after a holiday.
const RECHECK_AFTER: Duration = Duration::hours(4);

const NO_KEY: &str = "Add a price source key in Settings to fetch prices.";

/// Exchanges a typed symbol may name, and what their prices are in. London has listings in
/// pence, pounds and dollars, so all three are offered.
const EXCHANGES: [(&str, &[&str]); 20] = [
    (US_EXCHANGE, &["USD"]),
    ("LSE", &[PENCE, "GBP", "USD"]),
    ("XETRA", &["EUR"]),
    ("F", &["EUR"]),
    ("PA", &["EUR"]),
    ("AS", &["EUR"]),
    ("BR", &["EUR"]),
    ("MC", &["EUR"]),
    ("MI", &["EUR"]),
    ("LS", &["EUR"]),
    ("IR", &["EUR"]),
    ("HE", &["EUR"]),
    ("VI", &["EUR"]),
    ("TO", &["CAD"]),
    ("V", &["CAD"]),
    ("AU", &["AUD"]),
    ("NSE", &["INR"]),
    ("BSE", &["INR"]),
    ("TSE", &["JPY"]),
    (CRYPTO_EXCHANGE, &["USD"]),
];

/// The user's keys, and the sources that turned out not to work during this run.
struct Keys {
    keys: HashMap<PriceSourceType, String>,
    stopped: HashMap<PriceSourceType, PriceSourceError>,
}

#[derive(Clone)]
pub struct PriceService {
    pool: DbPool,
    sources: Arc<PriceSources>,
    /// Absent in a worker that has no key for exchange rates.
    rates: Option<Arc<dyn ExchangeRateProvider>>,
    /// The request is only being rehearsed (#114): nothing is asked for, because the real
    /// run follows at once and the plans allow few calls.
    rehearsal: bool,
}

impl PriceService {
    pub fn new(
        pool: DbPool,
        sources: Arc<PriceSources>,
        rates: Option<Arc<dyn ExchangeRateProvider>>,
    ) -> Self {
        Self {
            pool,
            sources,
            rates,
            rehearsal: false,
        }
    }

    pub fn of(state: &AppState) -> Self {
        Self {
            rehearsal: state.external_writes.rehearsal().is_some(),
            ..Self::new(
                state.db.clone(),
                state.price_sources.clone(),
                Some(state.exchange_rate_provider.clone()),
            )
        }
    }

    // ------------------------------------------------------------------ keys

    pub async fn list_sources(&self, user_id: Uuid) -> Result<Vec<PriceSourceResponse>, ApiError> {
        let keys = in_transaction(&self.pool, "price source keys", move |conn| {
            market_price::list_keys_conn(conn, user_id)
        })
        .await?;
        Ok(self
            .sources
            .iter()
            .filter(|source| source.needs_key())
            .map(|source| {
                let source = source.source();
                let key = keys.iter().find(|key| key.source == source);
                PriceSourceResponse {
                    source,
                    name: source.label(),
                    has_key: key.is_some(),
                    added_at: key.map(|key| key.created_at),
                }
            })
            .collect())
    }

    /// Store a key after the source accepted it.
    pub async fn set_key(
        &self,
        user_id: Uuid,
        source: PriceSourceType,
        key: &str,
    ) -> Result<(), ApiError> {
        let key = key.trim().to_string();
        if key.is_empty() || key.chars().count() > 200 {
            return Err(ApiError::Validation("Enter your key.".to_string()));
        }
        let asked = self.source(source)?;
        if !asked.needs_key() {
            return Err(ApiError::Validation(format!(
                "{} needs no key.",
                source.label()
            )));
        }
        if !self.rehearsal {
            match asked.check_key(&key).await {
                // Out of calls for today still means that the key works.
                Ok(()) | Err(PriceSourceError::LimitReached) => {}
                Err(e @ PriceSourceError::Unavailable) => {
                    return Err(ApiError::External(format!(
                        "{} {e}, so the key could not be checked. Try again in a few minutes.",
                        source.label()
                    )));
                }
                Err(e) => {
                    return Err(ApiError::Validation(format!("{} {e}.", source.label())));
                }
            }
        }
        let encrypted =
            encryption::encrypt_credentials(&json!({ "api_key": key })).map_err(|e| {
                tracing::error!("Failed to encrypt a price source key: {}", e);
                ApiError::Internal
            })?;
        in_transaction(&self.pool, "store price source key", move |conn| {
            market_price::set_key_conn(conn, user_id, source, &encrypted)
        })
        .await
    }

    pub async fn delete_key(&self, user_id: Uuid, source: PriceSourceType) -> Result<(), ApiError> {
        let found = in_transaction(&self.pool, "delete price source key", move |conn| {
            market_price::delete_key_conn(conn, user_id, source)
        })
        .await?;
        if !found {
            return Err(ApiError::NotFound(format!(
                "There is no key for {}",
                source.label()
            )));
        }
        Ok(())
    }

    fn source(&self, wanted: PriceSourceType) -> Result<&Arc<dyn PriceSource>, ApiError> {
        self.sources
            .iter()
            .find(|source| source.source() == wanted)
            .ok_or_else(|| ApiError::NotFound("There is no such price source".to_string()))
    }

    async fn keys(&self, user_id: Uuid) -> Result<Keys, ApiError> {
        let stored = in_transaction(&self.pool, "price source keys", move |conn| {
            market_price::list_keys_conn(conn, user_id)
        })
        .await?;
        let mut keys = HashMap::new();
        for record in stored {
            let secret = encryption::decrypt_credentials(&record.encrypted_key).map_err(|e| {
                tracing::error!("Failed to decrypt a price source key: {}", e);
                ApiError::Internal
            })?;
            if let Some(key) = secret.get("api_key").and_then(|key| key.as_str()) {
                keys.insert(record.source, key.to_string());
            }
        }
        Ok(Keys {
            keys,
            stopped: HashMap::new(),
        })
    }

    // ------------------------------------------------------------ instruments

    /// Find instruments by name. Costs one of the day's calls, so it runs when the user
    /// asks for it, not on every key press. What was typed can always be used as a symbol.
    pub async fn search(&self, user_id: Uuid, query: &str) -> Result<InstrumentSearch, ApiError> {
        let query = query.trim();
        if query.is_empty() || query.chars().count() > 100 {
            return Err(ApiError::Validation(
                "Enter a name or a symbol.".to_string(),
            ));
        }
        let keys = self.keys(user_id).await?;
        let mut matches = Vec::new();
        let mut note = None;
        match keys.keys.get(&PriceSourceType::Eodhd) {
            None => {
                note = Some(
                    "Add an EODHD key in Settings to search by name. You can use a symbol \
                     without one."
                        .to_string(),
                );
            }
            Some(key) => match self
                .source(PriceSourceType::Eodhd)?
                .search(key, query)
                .await
            {
                Ok(found) if found.is_empty() => {
                    note = Some("Nothing found by that name.".to_string());
                }
                Ok(found) => matches = found,
                Err(PriceSourceError::NotCovered) => {
                    note = Some("Your EODHD plan has no search. Use the symbol.".to_string());
                }
                Err(e) => note = Some(format!("EODHD {e}. You can still use a symbol.")),
            },
        }
        let mut typed = typed_as_symbol(query);
        typed.retain(|t| {
            !matches
                .iter()
                .any(|m| m.symbol == t.symbol && m.exchange == t.exchange)
        });
        Ok(InstrumentSearch {
            matches,
            typed,
            note,
        })
    }

    /// The latest price of something the user may be about to add.
    pub async fn preview_price(
        &self,
        user_id: Uuid,
        request: InstrumentRequest,
    ) -> Result<InstrumentPrice, ApiError> {
        let instrument = parse_instrument(request)?;
        let price = self.ensure_price(user_id, &instrument).await?;
        Ok(match price {
            Ok(price) => InstrumentPrice {
                price: Some(plain_string(&instrument.unit_price(&price.price))),
                price_currency: instrument.currency,
                day: Some(price.day),
                source: Some(price.source),
                problem: None,
            },
            Err(problem) => InstrumentPrice {
                price: None,
                price_currency: instrument.currency,
                day: None,
                source: None,
                problem: Some(problem),
            },
        })
    }

    /// What some units and cash are worth, by the rule the balance uses.
    pub async fn preview_value(&self, query: ValuePreviewQuery) -> Result<ValuePreview, ApiError> {
        let rate = self.rate(query.price_currency, query.currency).await?;
        let value = unit_value::units_value(&query.units, &query.price, &rate);
        let total = &value + query.cash.unwrap_or_default();
        Ok(ValuePreview {
            value: money_string(&value),
            total: money_string(&total),
        })
    }

    /// The latest price, fetched first when a newer one should exist. The inner error says
    /// why there is none at all.
    pub async fn ensure_price(
        &self,
        user_id: Uuid,
        instrument: &Instrument,
    ) -> Result<Result<MarketPrice, String>, ApiError> {
        let outcome = if self.rehearsal {
            self.stand_in_price(user_id, instrument).await?;
            Ok(())
        } else {
            let mut keys = self.keys(user_id).await?;
            match self.refresh_symbol(user_id, &mut keys, instrument).await? {
                PriceOutcome::Failed(problem) => Err(problem),
                PriceOutcome::NoKey => Err(NO_KEY.to_string()),
                PriceOutcome::Updated | PriceOutcome::UpToDate => Ok(()),
            }
        };
        Ok(match self.latest(user_id, instrument).await? {
            Some(price) => Ok(price),
            None => Err(outcome.err().unwrap_or_else(|| {
                "The price source has no price for this symbol yet.".to_string()
            })),
        })
    }

    async fn latest(
        &self,
        user_id: Uuid,
        instrument: &Instrument,
    ) -> Result<Option<MarketPrice>, ApiError> {
        let (symbol, exchange) = (instrument.symbol.clone(), instrument.exchange.clone());
        in_transaction(&self.pool, "latest price", move |conn| {
            market_price::latest_conn(conn, user_id, &symbol, &exchange)
        })
        .await
    }

    /// A rehearsal is rolled back, so any price will do where none is stored.
    async fn stand_in_price(&self, user_id: Uuid, instrument: &Instrument) -> Result<(), ApiError> {
        if self.latest(user_id, instrument).await?.is_none() {
            self.set_price(user_id, instrument, &BigDecimal::from(1))
                .await?;
        }
        Ok(())
    }

    /// Store a price typed by the user, in the instrument's currency. It counts from today
    /// until a source has a closing price for a later day.
    pub async fn set_price(
        &self,
        user_id: Uuid,
        instrument: &Instrument,
        price: &BigDecimal,
    ) -> Result<(), ApiError> {
        let today = Utc::now().date_naive();
        self.store_price(user_id, instrument, price, today, PriceSourceType::User)
            .await
    }

    /// Store a price that is no closing price from a source.
    pub async fn store_price(
        &self,
        user_id: Uuid,
        instrument: &Instrument,
        price: &BigDecimal,
        day: NaiveDate,
        source: PriceSourceType,
    ) -> Result<(), ApiError> {
        let price = MarketPrice {
            user_id,
            symbol: instrument.symbol.clone(),
            exchange: instrument.exchange.clone(),
            day,
            price: instrument.quote(price),
            source,
        };
        in_transaction(&self.pool, "store price", move |conn| {
            market_price::upsert_prices_conn(conn, &[price])
        })
        .await
    }

    /// What one unit of `from` is in `into` today.
    pub async fn rate(
        &self,
        from: CurrencyCode,
        into: CurrencyCode,
    ) -> Result<BigDecimal, ApiError> {
        let unknown = || {
            ApiError::External(format!(
                "There is no exchange rate from {} to {} right now. Try again in a few minutes.",
                from.as_str(),
                into.as_str()
            ))
        };
        if from == into {
            return Ok(BigDecimal::from(1));
        }
        let rates = self.rates.as_ref().ok_or_else(unknown)?;
        rates
            .convert_currency(&BigDecimal::from(1), from, into)
            .await
            .map_err(|_| unknown())
    }

    // ---------------------------------------------------------------- refresh

    /// Fetch what is missing for everything the user holds, or for one account.
    pub async fn refresh(
        &self,
        user_id: Uuid,
        account_id: Option<Uuid>,
    ) -> Result<PriceRefreshReport, ApiError> {
        if self.rehearsal {
            return Ok(PriceRefreshReport::default());
        }
        let held = self.held(user_id, account_id).await?;
        let mut keys = self.keys(user_id).await?;

        let mut symbols = Vec::new();
        let mut done = HashSet::new();
        for (instrument, _) in &held {
            if !done.insert((instrument.symbol.as_str(), instrument.exchange.as_str())) {
                continue;
            }
            let (status, error) = match self.refresh_symbol(user_id, &mut keys, instrument).await? {
                PriceOutcome::Updated => (PriceRefreshStatus::Updated, None),
                PriceOutcome::UpToDate => (PriceRefreshStatus::UpToDate, None),
                PriceOutcome::NoKey => (PriceRefreshStatus::ByHand, None),
                PriceOutcome::Failed(problem) => (PriceRefreshStatus::Failed, Some(problem)),
            };
            symbols.push(SymbolRefresh {
                symbol: instrument.symbol.clone(),
                exchange: instrument.exchange.clone(),
                name: instrument.name.clone(),
                status,
                error,
            });
        }
        let stale_rates = self.refresh_rates(user_id, &held).await?;
        Ok(PriceRefreshReport::of(symbols, stale_rates))
    }

    /// What the user holds, with the currency of the account it is in. Archived accounts
    /// keep the price they had.
    async fn held(
        &self,
        user_id: Uuid,
        account_id: Option<Uuid>,
    ) -> Result<Vec<(Instrument, CurrencyCode)>, ApiError> {
        let currencies: HashMap<Uuid, CurrencyCode> =
            account::list_visible_by_user(&self.pool, user_id, false)
                .await?
                .into_iter()
                .filter(|account| account_id.is_none_or(|id| id == account.id))
                .map(|account| (account.id, account.currency))
                .collect();
        in_transaction(&self.pool, "held instruments", move |conn| {
            let mut held = Vec::new();
            for account in unit_value::load_conn(conn, Scope::User(user_id), Prices::Latest)? {
                if let Some(currency) = currencies.get(&account.account_id) {
                    held.extend(
                        account
                            .held()
                            .iter()
                            .map(|h| (h.holding.instrument(), *currency)),
                    );
                }
            }
            held.sort_by(|(a, _), (b, _)| a.symbol.cmp(&b.symbol));
            Ok(held)
        })
        .await
    }

    /// Store today's exchange rates; returns the currencies there was none for.
    async fn refresh_rates(
        &self,
        user_id: Uuid,
        held: &[(Instrument, CurrencyCode)],
    ) -> Result<Vec<CurrencyCode>, ApiError> {
        let pairs: HashSet<(CurrencyCode, CurrencyCode)> = held
            .iter()
            .map(|(instrument, into)| (instrument.currency, *into))
            .filter(|(from, into)| from != into)
            .collect();
        let mut stale = Vec::new();
        for (from, into) in pairs {
            let Ok(rate) = self.rate(from, into).await else {
                tracing::warn!(
                    "No exchange rate from {} to {}",
                    from.as_str(),
                    into.as_str()
                );
                if !stale.contains(&from) {
                    stale.push(from);
                }
                continue;
            };
            in_transaction(&self.pool, "store exchange rate", move |conn| {
                let today = Utc::now().date_naive();
                holding::set_rate_conn(conn, user_id, (from, into), &rate, today)
            })
            .await?;
        }
        Ok(stale)
    }

    /// Bring one symbol up to date, asking the sources in order.
    async fn refresh_symbol(
        &self,
        user_id: Uuid,
        keys: &mut Keys,
        instrument: &Instrument,
    ) -> Result<PriceOutcome, ApiError> {
        let can_ask = |source: &Arc<dyn PriceSource>| {
            source.covers(instrument)
                && (!source.needs_key() || keys.keys.contains_key(&source.source()))
        };
        if !self.sources.iter().any(can_ask) {
            return Ok(PriceOutcome::NoKey);
        }
        let now = Utc::now();
        let today = now.date_naive();
        let (symbol, exchange) = (instrument.symbol.clone(), instrument.exchange.clone());
        let (latest, checked_at) = in_transaction(&self.pool, "stored price", move |conn| {
            let latest = market_price::latest_fetched_day_conn(conn, user_id, &symbol, &exchange)?;
            let checked = market_price::list_checks_conn(conn, user_id)?
                .into_iter()
                .find(|c| c.symbol == symbol && c.exchange == exchange && c.error.is_none())
                .map(|c| c.checked_at);
            Ok((latest, checked))
        })
        .await?;
        let is_latest = |day| day >= last_close_day(instrument.kind, today);
        if latest.is_some_and(|day| is_latest(day) || just_checked(checked_at, now)) {
            return Ok(PriceOutcome::UpToDate);
        }

        let from = match latest {
            Some(day) => day + Days::new(1),
            None => today - Days::new(HISTORY_DAYS),
        };
        let fetched = self.ask(keys, instrument, from, latest.is_none()).await;
        let (outcome, error, prices) = match fetched {
            Ok((source, closes)) => {
                let prices: Vec<MarketPrice> = closes
                    .into_iter()
                    // A price dated today is still moving.
                    .filter(|close| close.day < today)
                    .map(|close| MarketPrice {
                        user_id,
                        symbol: instrument.symbol.clone(),
                        exchange: instrument.exchange.clone(),
                        day: close.day,
                        price: close.price,
                        source,
                    })
                    .collect();
                let outcome = if prices.is_empty() {
                    PriceOutcome::UpToDate
                } else {
                    PriceOutcome::Updated
                };
                (outcome, None, prices)
            }
            Err(problem) => (
                PriceOutcome::Failed(problem.clone()),
                Some(problem),
                Vec::new(),
            ),
        };
        let (symbol, exchange) = (instrument.symbol.clone(), instrument.exchange.clone());
        in_transaction(&self.pool, "store prices", move |conn| {
            if !prices.is_empty() {
                market_price::upsert_prices_conn(conn, &prices)?;
            }
            market_price::record_check_conn(conn, user_id, &symbol, &exchange, error.as_deref())
        })
        .await?;
        Ok(outcome)
    }

    /// The first source with an answer. The problem reported is the one of the first
    /// source asked, which is the main one.
    async fn ask(
        &self,
        keys: &mut Keys,
        instrument: &Instrument,
        from: NaiveDate,
        first_fetch: bool,
    ) -> Result<(PriceSourceType, Vec<DailyClose>), String> {
        let mut problem = None;
        for source in self.sources.iter().filter(|s| s.covers(instrument)) {
            let name = source.source();
            let key = match keys.keys.get(&name) {
                Some(key) => key.as_str(),
                None if source.needs_key() => continue,
                None => "",
            };
            let error = match keys.stopped.get(&name) {
                Some(error) => error.clone(),
                None => match source.daily_closes(key, instrument, from).await {
                    // Nothing in a whole year means the source doesn't know the symbol.
                    Ok(closes) if closes.is_empty() && first_fetch => {
                        if source.needs_key() {
                            PriceSourceError::NotCovered
                        } else {
                            PriceSourceError::NoPrice
                        }
                    }
                    Ok(closes) => return Ok((name, closes)),
                    Err(error) => {
                        if error.stops_the_source() {
                            keys.stopped.insert(name, error.clone());
                        }
                        error
                    }
                },
            };
            problem.get_or_insert_with(|| format!("{} {error}.", name.label()));
        }
        Err(problem.unwrap_or_else(|| NO_KEY.to_string()))
    }
}

/// The daily job runs from this hour (UTC) on, when yesterday's US closing prices are in.
const DAILY_REFRESH_HOUR: u32 = 6;

/// Queue today's price refresh for every user with an account valued by units. Safe to call
/// as often as the worker polls: a user gets one job a day.
pub async fn queue_daily_refresh(pool: &DbPool, now: DateTime<Utc>) -> Result<usize, ApiError> {
    let Some(due_from) = now
        .date_naive()
        .and_hms_opt(DAILY_REFRESH_HOUR, 0, 0)
        .map(|due| due.and_utc())
        .filter(|due| now >= *due)
    else {
        return Ok(0);
    };
    in_transaction(pool, "queue price refreshes", move |conn| {
        let jobs: Vec<NewBackgroundJob> =
            holding::users_without_refresh_since_conn(conn, due_from)?
                .into_iter()
                .map(|user_id| NewBackgroundJob {
                    user_id,
                    job_type: JobType::PriceRefresh,
                    status: JobStatus::Pending,
                    previous_job_id: None,
                    input: None,
                })
                .collect();
        Ok(diesel::insert_into(background_jobs::table)
            .values(&jobs)
            .execute(conn)?)
    })
    .await
}

enum PriceOutcome {
    Updated,
    UpToDate,
    NoKey,
    Failed(String),
}

fn just_checked(checked_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    checked_at.is_some_and(|at| now - at < RECHECK_AFTER)
}

/// The last day before `today` that can have a closing price. Holidays are not known here.
pub fn last_close_day(kind: HoldingKind, today: NaiveDate) -> NaiveDate {
    let mut day = today - Days::new(1);
    while !kind.trades_daily() && matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
        day = day - Days::new(1);
    }
    day
}

/// Check an instrument from a request. The symbol ends up in a URL, so only what symbols
/// are made of gets through.
pub fn parse_instrument(request: InstrumentRequest) -> Result<Instrument, ApiError> {
    let invalid = |text: &str| Err(ApiError::Validation(text.to_string()));
    let symbol = request.symbol.trim().to_uppercase();
    let exchange = request.exchange.trim().to_uppercase();
    let plain = |text: &str| {
        text.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    if symbol.is_empty() || symbol.len() > 32 || !plain(&symbol) {
        return invalid("This is not a symbol. Symbols have letters, digits and dashes.");
    }
    if exchange.is_empty() || exchange.len() > 16 || !plain(&exchange) {
        return invalid("This is not an exchange code.");
    }
    if (request.kind == HoldingKind::Crypto) != (exchange == CRYPTO_EXCHANGE) {
        return invalid("Coins are listed on the CC exchange, and nothing else is.");
    }
    let quoted_in_pence = request.price_currency.eq_ignore_ascii_case(PENCE);
    let currency = if quoted_in_pence {
        CurrencyCode::Gbp
    } else {
        CurrencyCode::from_code(&request.price_currency).ok_or_else(|| {
            ApiError::Validation(format!(
                "Prices in {} are not supported.",
                request.price_currency
            ))
        })?
    };
    let name: String = request
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(&symbol)
        .chars()
        .take(255)
        .collect();
    Ok(Instrument {
        symbol,
        exchange,
        name,
        kind: request.kind,
        currency,
        quoted_in_pence,
    })
}

/// What was typed, read as a symbol: `AMZN` is a US listing or a coin, `VOD.LSE` names its
/// exchange, and `BRK.B` is a US share class. Empty when it can't be a symbol.
pub fn typed_as_symbol(text: &str) -> Vec<InstrumentMatch> {
    let text = text.trim().to_uppercase();
    let is_symbol = |s: &str| {
        !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let named = text.rsplit_once('.').and_then(|(symbol, code)| {
        let (exchange, currencies) = EXCHANGES.iter().find(|(name, _)| *name == code)?;
        Some((symbol.to_string(), *exchange, *currencies))
    });
    let explicit = named.is_some();
    let (symbol, exchange, currencies) =
        named.unwrap_or_else(|| (text.replace('.', "-"), US_EXCHANGE, &["USD"]));
    if !is_symbol(&symbol) {
        return Vec::new();
    }
    let offer = |symbol: &str, exchange: &str, kind, price_currency: &str| InstrumentMatch {
        symbol: symbol.to_string(),
        exchange: exchange.to_string(),
        name: symbol.to_string(),
        kind,
        price_currency: price_currency.to_string(),
    };
    // Coins are pairs: BTC-USD.
    let pair = |symbol: &str| match symbol.rsplit_once('-') {
        Some((_, currency)) if CurrencyCode::from_code(currency).is_some() => {
            (symbol.to_string(), currency.to_string())
        }
        _ => (format!("{symbol}-USD"), "USD".to_string()),
    };
    let coin = || {
        let (symbol, currency) = pair(&symbol);
        offer(&symbol, CRYPTO_EXCHANGE, HoldingKind::Crypto, &currency)
    };
    if exchange == CRYPTO_EXCHANGE {
        return vec![coin()];
    }
    let mut offers = Vec::new();
    for currency in currencies {
        offers.push(offer(&symbol, exchange, HoldingKind::Stock, currency));
        offers.push(offer(&symbol, exchange, HoldingKind::Fund, currency));
    }
    if !explicit {
        offers.push(coin());
    }
    offers
}
