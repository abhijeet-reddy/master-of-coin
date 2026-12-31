//! Alpha Vantage, the optional second price source.
//!
//! Endpoint: `GET /query` with `TIME_SERIES_DAILY` or `DIGITAL_CURRENCY_DAILY`. It answers
//! 200 to everything; a refusal is a JSON object with a message instead of prices.
//! The free plan allows 25 calls a day and goes back 100 days.

use std::collections::BTreeMap;

use async_trait::async_trait;
use bigdecimal::{BigDecimal, Signed};
use chrono::NaiveDate;
use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;

use crate::models::holding::{Instrument, InstrumentMatch};
use crate::types::{HoldingKind, PriceSourceType};

use super::{DailyClose, PriceSource, PriceSourceError, US_EXCHANGE, fetch};

const BASE_URL: &str = "https://www.alphavantage.co";
/// A symbol every key can read, the public demo key included.
const KEY_CHECK_SYMBOL: &str = "IBM";

#[derive(Debug, Deserialize)]
struct Bar {
    #[serde(rename = "4. close")]
    close: BigDecimal,
}

pub struct AlphaVantage {
    client: Client,
    base_url: String,
}

impl AlphaVantage {
    pub fn new(client: Client) -> Self {
        Self::at(client, BASE_URL)
    }

    /// Alpha Vantage at another address, for tests.
    pub fn at(client: Client, base_url: impl Into<String>) -> Self {
        Self {
            client,
            base_url: base_url.into(),
        }
    }

    /// Read an answer with daily prices, oldest first.
    pub fn read_closes(body: &str) -> Result<Vec<DailyClose>, PriceSourceError> {
        let mut answer: serde_json::Map<String, Value> =
            serde_json::from_str(body).map_err(unreadable)?;
        let Some(series) = answer
            .keys()
            .find(|name| name.starts_with("Time Series"))
            .cloned()
        else {
            return Err(refusal(&answer));
        };
        let bars: BTreeMap<NaiveDate, Bar> =
            serde_json::from_value(answer.remove(&series).unwrap_or_default())
                .map_err(unreadable)?;
        Ok(bars
            .into_iter()
            .filter(|(_, bar)| bar.close.is_positive())
            .map(|(day, bar)| DailyClose {
                day,
                price: bar.close,
            })
            .collect())
    }

    async fn ask(
        &self,
        key: &str,
        params: &[(&str, &str)],
    ) -> Result<Vec<DailyClose>, PriceSourceError> {
        let request = self
            .client
            .get(format!("{}/query", self.base_url))
            .query(params)
            .query(&[("apikey", key)]);
        let (status, body) = fetch(self.source(), request).await?;
        if !status.is_success() {
            tracing::warn!("Alpha Vantage answered {}", status);
            return Err(PriceSourceError::Unavailable);
        }
        Self::read_closes(&body)
    }
}

fn unreadable(e: serde_json::Error) -> PriceSourceError {
    tracing::warn!("Alpha Vantage sent an unreadable answer: {}", e);
    PriceSourceError::Unreadable
}

/// Which refusal an answer without prices is. The message is prose, so it is read by the
/// words that tell the cases apart.
fn refusal(answer: &serde_json::Map<String, Value>) -> PriceSourceError {
    let text = ["Error Message", "Information", "Note"]
        .iter()
        .find_map(|name| answer.get(*name).and_then(Value::as_str))
        .unwrap_or_default()
        .to_lowercase();
    if text.contains("apikey is invalid") || text.contains("apikey") && text.contains("missing") {
        PriceSourceError::KeyRefused
    } else if text.contains("requests per day") || text.contains("rate limit") {
        PriceSourceError::LimitReached
    } else {
        PriceSourceError::NotCovered
    }
}

/// Alpha Vantage's name for a listing, when it covers the exchange.
fn listing(instrument: &Instrument) -> Option<String> {
    let suffix = match instrument.exchange.as_str() {
        US_EXCHANGE => "",
        "LSE" => ".LON",
        "XETRA" => ".DEX",
        "TO" => ".TRT",
        "V" => ".TRV",
        _ => return None,
    };
    Some(format!("{}{}", instrument.symbol, suffix))
}

#[async_trait]
impl PriceSource for AlphaVantage {
    fn source(&self) -> PriceSourceType {
        PriceSourceType::AlphaVantage
    }

    async fn daily_closes(
        &self,
        key: &str,
        instrument: &Instrument,
        from: NaiveDate,
    ) -> Result<Vec<DailyClose>, PriceSourceError> {
        let mut closes = if instrument.kind == HoldingKind::Crypto {
            let (coin, market) = instrument
                .symbol
                .rsplit_once('-')
                .ok_or(PriceSourceError::NotCovered)?;
            self.ask(
                key,
                &[
                    ("function", "DIGITAL_CURRENCY_DAILY"),
                    ("symbol", coin),
                    ("market", market),
                ],
            )
            .await?
        } else {
            let symbol = listing(instrument).ok_or(PriceSourceError::NotCovered)?;
            self.ask(
                key,
                &[("function", "TIME_SERIES_DAILY"), ("symbol", &symbol)],
            )
            .await?
        };
        closes.retain(|close| close.day >= from);
        Ok(closes)
    }

    /// Not offered: its search names no exchange codes the other source understands.
    async fn search(
        &self,
        _key: &str,
        _query: &str,
    ) -> Result<Vec<InstrumentMatch>, PriceSourceError> {
        Err(PriceSourceError::NotCovered)
    }

    async fn check_key(&self, key: &str) -> Result<(), PriceSourceError> {
        self.ask(
            key,
            &[
                ("function", "TIME_SERIES_DAILY"),
                ("symbol", KEY_CHECK_SYMBOL),
            ],
        )
        .await?;
        Ok(())
    }
}
