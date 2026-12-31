//! EODHD, the main price source: daily closes of stocks, funds and coins.
//!
//! Endpoints: `GET /api/eod/{SYMBOL}.{EXCHANGE}` and `GET /api/search/{query}`.
//! The free plan allows 20 calls a day and goes back one year.

use async_trait::async_trait;
use chrono::{Days, NaiveDate, Utc};
use reqwest::{Client, StatusCode};
use serde::Deserialize;

use crate::models::holding::{Instrument, InstrumentMatch};
use crate::types::{CurrencyCode, HoldingKind, PriceSourceType};
use crate::utils::decimal;

use super::{CRYPTO_EXCHANGE, DailyClose, PriceSource, PriceSourceError, US_EXCHANGE, fetch};

const BASE_URL: &str = "https://eodhd.com/api";
/// A symbol every key can read, the public demo key included.
const KEY_CHECK_SYMBOL: &str = "AMZN";
/// London quotes most shares in pence.
pub const PENCE: &str = "GBX";

/// One day of `/eod`, the fields used here.
#[derive(Debug, Deserialize)]
struct EodRow {
    date: NaiveDate,
    close: Option<f64>,
}

/// One result of `/search`, the fields used here.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SearchRow {
    code: String,
    exchange: String,
    name: Option<String>,
    #[serde(rename = "Type")]
    kind: Option<String>,
    currency: Option<String>,
}

pub struct Eodhd {
    client: Client,
    base_url: String,
}

impl Eodhd {
    pub fn new(client: Client) -> Self {
        Self::at(client, BASE_URL)
    }

    /// EODHD at another address, for tests.
    pub fn at(client: Client, base_url: impl Into<String>) -> Self {
        Self {
            client,
            base_url: base_url.into(),
        }
    }

    /// Read the answer of `/eod`.
    pub fn read_closes(body: &str) -> Result<Vec<DailyClose>, PriceSourceError> {
        let rows: Vec<EodRow> = serde_json::from_str(body).map_err(unreadable)?;
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let price = decimal::from_f64(row.close.filter(|close| *close > 0.0)?).ok()?;
                Some(DailyClose {
                    day: row.date,
                    price,
                })
            })
            .collect())
    }

    /// Read the answer of `/search`. Listings in a currency the app doesn't support, and
    /// things that are neither shares, funds nor coins, are left out.
    pub fn read_matches(body: &str) -> Result<Vec<InstrumentMatch>, PriceSourceError> {
        let rows: Vec<SearchRow> = serde_json::from_str(body).map_err(unreadable)?;
        let mut matches: Vec<InstrumentMatch> = rows
            .into_iter()
            .filter_map(|row| {
                let kind = kind_of(&row.exchange, row.kind.as_deref()?)?;
                let price_currency = row.currency?.to_uppercase();
                if price_currency != PENCE && CurrencyCode::from_code(&price_currency).is_none() {
                    return None;
                }
                Some(InstrumentMatch {
                    name: row.name.unwrap_or_else(|| row.code.clone()),
                    symbol: row.code,
                    exchange: row.exchange,
                    kind,
                    price_currency,
                })
            })
            .collect();
        // US listings first; otherwise the source's own order, by relevance.
        matches.sort_by_key(|m| m.exchange != US_EXCHANGE);
        Ok(matches)
    }
}

fn unreadable(e: serde_json::Error) -> PriceSourceError {
    tracing::warn!("EODHD sent an unreadable answer: {}", e);
    PriceSourceError::Unreadable
}

fn kind_of(exchange: &str, kind: &str) -> Option<HoldingKind> {
    let kind = kind.to_lowercase();
    if exchange == CRYPTO_EXCHANGE {
        Some(HoldingKind::Crypto)
    } else if kind.contains("etf") || kind.contains("fund") {
        Some(HoldingKind::Fund)
    } else if kind.contains("stock") {
        Some(HoldingKind::Stock)
    } else {
        None
    }
}

/// What a status means. EODHD answers 402 once the day's calls are used up, and 403 for
/// what the plan doesn't include.
fn check(status: StatusCode) -> Result<(), PriceSourceError> {
    match status.as_u16() {
        200..=299 => Ok(()),
        401 => Err(PriceSourceError::KeyRefused),
        402 | 429 => Err(PriceSourceError::LimitReached),
        403 | 404 => Err(PriceSourceError::NotCovered),
        code => {
            tracing::warn!("EODHD answered {}", code);
            Err(PriceSourceError::Unavailable)
        }
    }
}

#[async_trait]
impl PriceSource for Eodhd {
    fn source(&self) -> PriceSourceType {
        PriceSourceType::Eodhd
    }

    async fn daily_closes(
        &self,
        key: &str,
        instrument: &Instrument,
        from: NaiveDate,
    ) -> Result<Vec<DailyClose>, PriceSourceError> {
        // `price_service` lets only letters, digits and dashes into a symbol.
        let request = self
            .client
            .get(format!(
                "{}/eod/{}.{}",
                self.base_url, instrument.symbol, instrument.exchange
            ))
            .query(&[
                ("from", from.to_string().as_str()),
                ("fmt", "json"),
                ("api_token", key),
            ]);
        let (status, body) = fetch(self.source(), request).await?;
        check(status)?;
        Self::read_closes(&body)
    }

    async fn search(
        &self,
        key: &str,
        query: &str,
    ) -> Result<Vec<InstrumentMatch>, PriceSourceError> {
        let mut url = reqwest::Url::parse(&self.base_url).map_err(|e| {
            tracing::error!("The EODHD address is not a URL: {}", e);
            PriceSourceError::Unavailable
        })?;
        // Pushed as a segment, so the user's text is escaped.
        if let Ok(mut path) = url.path_segments_mut() {
            path.extend(["search", query]);
        }
        let request =
            self.client
                .get(url)
                .query(&[("limit", "15"), ("fmt", "json"), ("api_token", key)]);
        let (status, body) = fetch(self.source(), request).await?;
        check(status)?;
        Self::read_matches(&body)
    }

    async fn check_key(&self, key: &str) -> Result<(), PriceSourceError> {
        let instrument = Instrument {
            symbol: KEY_CHECK_SYMBOL.to_string(),
            exchange: US_EXCHANGE.to_string(),
            name: String::new(),
            kind: HoldingKind::Stock,
            currency: CurrencyCode::Usd,
            quoted_in_pence: false,
        };
        let week_ago = Utc::now().date_naive() - Days::new(7);
        self.daily_closes(key, &instrument, week_ago).await?;
        Ok(())
    }
}
