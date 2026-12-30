use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::types::CurrencyCode;

/// Query parameters for exchange rates endpoint
#[derive(Debug, Deserialize)]
pub struct ExchangeRateQuery {
    /// Base currency code (defaults to user's primary currency or EUR)
    pub base: Option<crate::types::CurrencyCode>,
}

/// Response structure for exchange rates API
#[derive(Debug, Serialize, Deserialize)]
pub struct ExchangeRateResponse {
    /// Result status (always "success" for successful responses)
    pub result: String,
    /// Base currency code
    pub base_code: String,
    /// Map of currency codes to their exchange rates
    pub conversion_rates: HashMap<String, String>,
}

/// Query parameters for `GET /exchange-rates/into`
#[derive(Debug, Deserialize)]
pub struct RatesIntoQuery {
    /// Currency to convert into (defaults to the user's default currency)
    pub currency: Option<CurrencyCode>,
}

/// Response for `GET /exchange-rates/into`
#[derive(Debug, Serialize)]
pub struct RatesIntoResponse {
    /// The currency the rates convert into
    pub currency: CurrencyCode,
    /// How much `currency` one unit of each currency buys
    pub rates: HashMap<CurrencyCode, String>,
    /// Supported currencies whose rate is unavailable right now
    pub missing: Vec<CurrencyCode>,
}
