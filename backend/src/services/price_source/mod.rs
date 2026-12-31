//! Where market prices come from (#418).
//!
//! EODHD and Alpha Vantage are asked with the user's own key: neither allows its data to be
//! shared between people. The Indian files need none (#425). A source only knows how to ask and how to read the answer; when to ask
//! and what to store is decided in [`super::price_service`].

pub mod alpha_vantage;
pub mod eodhd;
pub mod india;

use std::sync::Arc;

use async_trait::async_trait;
use bigdecimal::BigDecimal;
use chrono::NaiveDate;

use crate::models::holding::{Instrument, InstrumentMatch};
use crate::services::http_clients::ProviderClients;
use crate::types::PriceSourceType;

pub use alpha_vantage::AlphaVantage;
pub use eodhd::Eodhd;
pub use india::{Amfi, IndiaExchanges};

/// The exchange code for coins.
pub const CRYPTO_EXCHANGE: &str = "CC";
/// The exchange code for every US exchange.
pub const US_EXCHANGE: &str = "US";
/// The exchange code for Indian mutual funds, which AMFI publishes the prices of. Their
/// symbol is their ISIN.
pub const AMFI_EXCHANGE: &str = "AMFI";

/// Whether a symbol is an ISIN, such as `INE062A01020`.
pub fn is_isin(symbol: &str) -> bool {
    symbol.len() == 12
        && symbol.is_ascii()
        && symbol.bytes().take(2).all(|b| b.is_ascii_uppercase())
        && symbol
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && symbol.ends_with(|c: char| c.is_ascii_digit())
}

/// The closing price of one day, as the market quotes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyClose {
    pub day: NaiveDate,
    pub price: BigDecimal,
}

/// Why a source gave no answer. The texts are shown to the user after the source's name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PriceSourceError {
    #[error("did not accept your key")]
    KeyRefused,
    #[error("has no more price lookups for today on your plan")]
    LimitReached,
    #[error("has no prices for this symbol on your plan")]
    NotCovered,
    /// [`Self::NotCovered`] for a source without plans.
    #[error("gave no price for this symbol")]
    NoPrice,
    #[error("did not answer")]
    Unavailable,
    #[error("sent an answer that could not be read")]
    Unreadable,
}

impl PriceSourceError {
    /// Whether asking the same source for another symbol would fail the same way.
    pub fn stops_the_source(&self) -> bool {
        !matches!(self, Self::NotCovered | Self::Unreadable)
    }
}

#[async_trait]
pub trait PriceSource: Send + Sync {
    fn source(&self) -> PriceSourceType;

    /// Whether it only answers with a key of the user's.
    fn needs_key(&self) -> bool {
        true
    }

    /// Whether it is worth asking for an instrument. The sources with a key go by ticker,
    /// and a wasted question costs one of the day's calls.
    fn covers(&self, instrument: &Instrument) -> bool {
        instrument.exchange != AMFI_EXCHANGE && !is_isin(&instrument.symbol)
    }

    /// Closing prices from `from` on, oldest first. Empty when there are none yet.
    async fn daily_closes(
        &self,
        key: &str,
        instrument: &Instrument,
        from: NaiveDate,
    ) -> Result<Vec<DailyClose>, PriceSourceError>;

    /// Find instruments by name or symbol.
    async fn search(
        &self,
        key: &str,
        query: &str,
    ) -> Result<Vec<InstrumentMatch>, PriceSourceError>;

    /// Whether the source accepts the key.
    async fn check_key(&self, key: &str) -> Result<(), PriceSourceError>;
}

/// Every price source, in the order they are tried.
pub type PriceSources = Vec<Arc<dyn PriceSource>>;

pub fn all_price_sources(clients: &ProviderClients) -> PriceSources {
    vec![
        Arc::new(Eodhd::new(clients.prices.clone())),
        Arc::new(AlphaVantage::new(clients.prices.clone())),
        Arc::new(IndiaExchanges::new(clients.prices.clone())),
        Arc::new(Amfi::new(clients.prices.clone())),
    ]
}

/// Send a request and read the body. The URL holds the key, so it is never logged.
async fn fetch(
    source: PriceSourceType,
    request: reqwest::RequestBuilder,
) -> Result<(reqwest::StatusCode, String), PriceSourceError> {
    let unavailable = |e: reqwest::Error| {
        tracing::warn!("{} did not answer: {}", source.label(), e.without_url());
        PriceSourceError::Unavailable
    };
    let response = request.send().await.map_err(unavailable)?;
    let status = response.status();
    let body = response.text().await.map_err(unavailable)?;
    Ok((status, body))
}
