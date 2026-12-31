//! Trading 212 investment provider implementation.
//!
//! Uses the `authWithSecretKey` scheme (HTTP Basic Auth with API Key as username
//! and API Secret as password) to call the Trading 212 Public API.
//!
//! Endpoint: `GET /api/v0/equity/account/summary`
//! Stock value calculation: `investments.currentValue + cash.inPies`
//!
//! `totalValue` is not used: it includes the account's other cash wallets
//! (card EUR, GBP), which MOC tracks as their own accounts. `total - free`
//! on the old `/cash` endpoint counted that cash as stock value too.

use async_trait::async_trait;
use base64::Engine;
use bigdecimal::BigDecimal;
use chrono::Utc;
use reqwest::Client;
use serde::Deserialize;
use std::str::FromStr;

use crate::types::InvestmentProviderType;

use super::InvestmentProvider;
use super::types::{InvestmentProviderError, PortfolioSnapshot};

/// Trading 212 API response for `/equity/account/summary` (fields used here).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SummaryResponse {
    /// Account number, the same for every key of the account
    id: Option<i64>,
    /// Account primary currency, e.g. "EUR"
    currency: String,
    cash: SummaryCash,
    investments: SummaryInvestments,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SummaryCash {
    /// Cash allocated to pies but not yet invested; counted with the pie
    in_pies: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SummaryInvestments {
    /// Current market value of all positions
    current_value: f64,
    /// Cost basis of the positions
    total_cost: f64,
}

/// Trading 212 investment provider.
///
/// Fetches portfolio stock value (excluding uninvested cash) from the
/// Trading 212 Public API using the `authWithSecretKey` Basic Auth scheme.
pub struct Trading212Provider {
    client: Client,
}

impl Trading212Provider {
    /// Create a Trading 212 provider that sends its requests through `client`
    pub fn new(client: Client) -> Self {
        Self { client }
    }

    /// Build the base URL from the environment setting.
    /// Defaults to "live" if not specified.
    fn base_url(environment: &str) -> &str {
        match environment {
            "demo" => "https://demo.trading212.com",
            _ => "https://live.trading212.com",
        }
    }

    /// Read the body of an account summary fetched from `environment`.
    pub fn snapshot_from_summary(
        body: &str,
        environment: &str,
    ) -> Result<PortfolioSnapshot, InvestmentProviderError> {
        let summary: SummaryResponse = serde_json::from_str(body).map_err(|e| {
            InvestmentProviderError::InvalidResponse(format!(
                "Failed to parse Trading 212 summary response: {}",
                e
            ))
        })?;

        // Holdings at market value plus cash already committed to pies;
        // free cash and anything else in totalValue stay out. This sits
        // cash.inPies (cents) above the app's Investments tile, by design.
        let stock_value_f64 = summary.investments.current_value + summary.cash.in_pies;

        let stock_value =
            BigDecimal::from_str(&format!("{:.2}", stock_value_f64)).map_err(|e| {
                InvestmentProviderError::InvalidResponse(format!(
                    "Failed to convert stock value to BigDecimal: {}",
                    e
                ))
            })?;

        let invested_amount =
            BigDecimal::from_str(&format!("{:.2}", summary.investments.total_cost)).map_err(
                |e| {
                    InvestmentProviderError::InvalidResponse(format!(
                        "Failed to convert invested amount to BigDecimal: {}",
                        e
                    ))
                },
            )?;

        // Numbers are compared within one environment, named the way `base_url` reads it.
        let environment = if environment == "demo" {
            "demo"
        } else {
            "live"
        };
        Ok(PortfolioSnapshot {
            stock_value,
            invested_amount,
            currency: summary.currency,
            timestamp: Utc::now(),
            external_account_ref: summary.id.map(|id| format!("{environment}:{id}")),
        })
    }

    /// Build the Basic Auth header value from API key and secret.
    /// Format: `Basic base64(api_key:api_secret)`
    fn build_auth_header(api_key: &str, api_secret: &str) -> String {
        let credentials = format!("{}:{}", api_key, api_secret);
        let encoded = base64::engine::general_purpose::STANDARD.encode(credentials.as_bytes());
        format!("Basic {}", encoded)
    }
}

#[async_trait]
impl InvestmentProvider for Trading212Provider {
    fn provider_type(&self) -> InvestmentProviderType {
        InvestmentProviderType::Trading212
    }

    async fn get_portfolio_value(
        &self,
        credentials: &serde_json::Value,
    ) -> Result<PortfolioSnapshot, InvestmentProviderError> {
        // Extract credentials from JSON
        let api_key = credentials
            .get("api_key")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                InvestmentProviderError::InvalidResponse(
                    "Missing api_key in credentials".to_string(),
                )
            })?;

        let api_secret = credentials
            .get("api_secret")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                InvestmentProviderError::InvalidResponse(
                    "Missing api_secret in credentials".to_string(),
                )
            })?;

        let environment = credentials
            .get("environment")
            .and_then(|v| v.as_str())
            .unwrap_or("live");

        let base_url = Self::base_url(environment);
        let auth_header = Self::build_auth_header(api_key, api_secret);

        // Call GET /api/v0/equity/account/summary
        let url = format!("{}/api/v0/equity/account/summary", base_url);

        let response = self
            .client
            .get(&url)
            .header("Authorization", &auth_header)
            .send()
            .await
            .map_err(|e| InvestmentProviderError::NetworkError(e.to_string()))?;

        // Handle HTTP errors
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return match status.as_u16() {
                code @ (401 | 403) => Err(InvestmentProviderError::AuthenticationFailed(format!(
                    "Trading 212 returned {}: {}",
                    code, body
                ))),
                429 => {
                    // TODO: Parse x-ratelimit-reset header for retry timing
                    Err(InvestmentProviderError::RateLimited(None))
                }
                _ => Err(InvestmentProviderError::ApiError(format!(
                    "Trading 212 returned {}: {}",
                    status, body
                ))),
            };
        }

        let body = response.text().await.map_err(|e| {
            InvestmentProviderError::InvalidResponse(format!(
                "Failed to read Trading 212 summary response: {}",
                e
            ))
        })?;
        Self::snapshot_from_summary(&body, environment)
    }
}
