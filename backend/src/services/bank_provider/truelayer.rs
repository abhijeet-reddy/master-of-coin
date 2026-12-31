//! TrueLayer implementation of the BankProvider trait.
//!
//! Uses TrueLayer's Data API v1 to fetch accounts, transactions, and balances
//! via Open Banking. Supports both sandbox and production environments.

use async_trait::async_trait;
use bigdecimal::BigDecimal;
use chrono::{DateTime, Duration, NaiveDateTime, Utc};
use reqwest::Client;
use serde::Deserialize;
use std::env;
use std::str::FromStr;

use super::BankProvider;
use super::types::{BankAccount, BankBalance, BankProviderError, BankTokens, BankTransaction};
use crate::types::BankProviderType;

/// TrueLayer environment configuration
#[derive(Debug, Clone)]
pub enum TrueLayerEnvironment {
    Sandbox,
    Production,
}

impl TrueLayerEnvironment {
    fn auth_url(&self) -> &str {
        match self {
            TrueLayerEnvironment::Sandbox => "https://auth.truelayer-sandbox.com",
            TrueLayerEnvironment::Production => "https://auth.truelayer.com",
        }
    }

    fn api_url(&self) -> &str {
        match self {
            TrueLayerEnvironment::Sandbox => "https://api.truelayer-sandbox.com",
            TrueLayerEnvironment::Production => "https://api.truelayer.com",
        }
    }
}

/// TrueLayer bank provider implementation
pub struct TrueLayerProvider {
    http_client: Client,
    client_id: String,
    client_secret: String,
    environment: TrueLayerEnvironment,
    token_url: String,
    reauth_url: String,
    data_base_url: String,
}

// --- TrueLayer API response types ---

#[derive(Debug, Deserialize)]
struct TrueLayerTokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
    #[allow(dead_code)]
    token_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TrueLayerResultsWrapper<T> {
    results: Vec<T>,
}

#[derive(Debug, Deserialize)]
struct TrueLayerAccount {
    account_id: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    account_type: Option<String>,
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    account_number: Option<TrueLayerAccountNumber>,
}

#[derive(Debug, Deserialize)]
struct TrueLayerAccountNumber {
    #[serde(default)]
    number: Option<String>,
    #[serde(default)]
    sort_code: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TrueLayerTransaction {
    transaction_id: String,
    #[serde(default)]
    description: Option<String>,
    amount: f64,
    currency: String,
    timestamp: String,
    transaction_type: String,
    #[serde(default)]
    merchant_name: Option<String>,
    #[serde(default)]
    transaction_category: Option<String>,
}

impl From<TrueLayerTransaction> for BankTransaction {
    fn from(t: TrueLayerTransaction) -> Self {
        let timestamp = DateTime::parse_from_rfc3339(&t.timestamp)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());

        let amount = BigDecimal::from_str(&format!("{:.2}", t.amount))
            .unwrap_or_else(|_| BigDecimal::from(0));

        BankTransaction {
            transaction_id: t.transaction_id,
            description: t
                .description
                .unwrap_or_else(|| "No description".to_string()),
            amount,
            currency: t.currency,
            timestamp,
            transaction_type: t.transaction_type,
            merchant_name: t.merchant_name,
            category: t.transaction_category,
        }
    }
}

#[derive(Debug, Deserialize)]
struct TrueLayerBalance {
    current: f64,
    #[serde(default)]
    available: Option<f64>,
    #[serde(default)]
    overdraft: Option<f64>,
    currency: String,
    #[serde(default)]
    update_timestamp: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TrueLayerErrorResponse {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

impl TrueLayerProvider {
    /// Create a TrueLayerProvider that sends its requests through `http_client`
    pub fn new(
        http_client: Client,
        client_id: String,
        client_secret: String,
        environment: TrueLayerEnvironment,
    ) -> Self {
        let token_url = format!("{}/connect/token", environment.auth_url());
        let reauth_url = format!("{}/v1/reauthuri", environment.auth_url());
        let data_base_url = format!("{}/data/v1", environment.api_url());
        Self {
            http_client,
            client_id,
            client_secret,
            environment,
            token_url,
            reauth_url,
            data_base_url,
        }
    }

    /// Ask for tokens at `token_url` instead of TrueLayer (for tests)
    pub fn with_token_url(mut self, token_url: impl Into<String>) -> Self {
        self.token_url = token_url.into();
        self
    }

    /// Ask for reconnect links at `reauth_url` instead of TrueLayer (for tests)
    pub fn with_reauth_url(mut self, reauth_url: impl Into<String>) -> Self {
        self.reauth_url = reauth_url.into();
        self
    }

    /// Ask for bank data under `data_base_url` instead of TrueLayer (for tests)
    pub fn with_data_base_url(mut self, data_base_url: impl Into<String>) -> Self {
        self.data_base_url = data_base_url.into();
        self
    }

    /// Create a new TrueLayerProvider from environment variables
    ///
    /// Required env vars:
    /// - `TRUELAYER_CLIENT_ID`
    /// - `TRUELAYER_CLIENT_SECRET`
    ///
    /// Optional:
    /// - `TRUELAYER_ENVIRONMENT` — "sandbox" (default) or "production"
    pub fn from_env(http_client: Client) -> Result<Self, BankProviderError> {
        let client_id = env::var("TRUELAYER_CLIENT_ID").map_err(|_| {
            BankProviderError::ConfigurationError("TRUELAYER_CLIENT_ID not set".to_string())
        })?;
        let client_secret = env::var("TRUELAYER_CLIENT_SECRET").map_err(|_| {
            BankProviderError::ConfigurationError("TRUELAYER_CLIENT_SECRET not set".to_string())
        })?;

        let environment = match env::var("TRUELAYER_ENVIRONMENT")
            .unwrap_or_else(|_| "sandbox".to_string())
            .to_lowercase()
            .as_str()
        {
            "production" | "prod" => TrueLayerEnvironment::Production,
            _ => TrueLayerEnvironment::Sandbox,
        };

        tracing::info!(
            "TrueLayer provider configured for {:?} environment",
            environment
        );

        Ok(Self::new(
            http_client,
            client_id,
            client_secret,
            environment,
        ))
    }

    /// Build a Data API URL
    fn data_url(&self, path: &str) -> String {
        format!("{}{}", self.data_base_url, path)
    }

    /// Make an authenticated GET request to the TrueLayer Data API.
    ///
    /// `what` names the answer in the error when it can't be read
    async fn authenticated_get<T: serde::de::DeserializeOwned>(
        &self,
        access_token: &str,
        url: &str,
        what: &str,
    ) -> Result<T, BankProviderError> {
        let response = self
            .http_client
            .get(url)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| BankProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        if !status.is_success() {
            let body = response
                .text()
                .await
                .unwrap_or_else(|_| "Failed to read response body".to_string());
            return Err(classify_data_api_error(status.as_u16(), &body));
        }

        read_answer(response, what).await
    }
}

/// Read a successful answer from TrueLayer; `what` names it in the error.
///
/// The body holds the user's tokens (#399), bank data (#406) or a link that renews their
/// consent (#411), so no part of it goes into an error: errors are logged and sent to the
/// browser.
async fn read_answer<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
    what: &str,
) -> Result<T, BankProviderError> {
    let body = response
        .text()
        .await
        .map_err(|e| BankProviderError::NetworkError(e.to_string()))?;

    // serde's own message can quote a value from the body, so only the place is given
    serde_json::from_str(&body).map_err(|e| {
        BankProviderError::InvalidResponse(format!(
            "TrueLayer's {} answer could not be read (line {}, column {})",
            what,
            e.line(),
            e.column()
        ))
    })
}

/// Read the tokens from a successful `/connect/token` answer.
async fn read_tokens(response: reqwest::Response) -> Result<BankTokens, BankProviderError> {
    let tokens: TrueLayerTokenResponse = read_answer(response, "token").await?;

    Ok(BankTokens {
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        expires_at: tokens
            .expires_in
            .map(|secs| Utc::now() + Duration::seconds(secs)),
    })
}

/// Map a failed Data API response to a [`BankProviderError`].
///
/// Matches on TrueLayer's `error` code, never on message text
/// (see docs.truelayer.com/docs/data-api-errors):
/// - `403 sca_exceeded`: history older than 90 days is only reachable for a few
///   minutes after the user grants consent.
/// - `400 invalid_date_range`: the bank rejected the `from`/`to` range.
/// - `403 access_denied`: the consent expired or was revoked (the bank's own
///   code, e.g. `U028` "SCA Active check failed", sits inside it). Not
///   retryable; the user has to reconnect.
/// - `501 endpoint_not_supported`: the bank does not offer this data.
/// - other `5xx` (e.g. `503 provider_error`) and `429`: transient, retried later.
///
/// The raw body is logged here, on the server only; the returned variants that
/// reach the user carry readable text instead.
pub fn classify_data_api_error(status: u16, body: &str) -> BankProviderError {
    let code = serde_json::from_str::<TrueLayerErrorResponse>(body)
        .ok()
        .and_then(|e| e.error);

    let error = match (status, code.as_deref()) {
        (403, Some("sca_exceeded")) => BankProviderError::HistoryNotAvailable,
        (403, Some("access_denied")) => BankProviderError::ReauthRequired,
        (400, Some("invalid_date_range")) => BankProviderError::InvalidDateRange,
        (401, Some(e)) if e.contains("expired") || e.contains("invalid_token") => {
            BankProviderError::TokenExpired
        }
        (401, _) => BankProviderError::AuthenticationFailed(format!("HTTP 401: {}", body)),
        (429, _) => BankProviderError::RateLimited(None),
        (501, Some("endpoint_not_supported")) => BankProviderError::NotSupported,
        (500..=599, _) => BankProviderError::ProviderUnavailable,
        _ => BankProviderError::ApiError(format!(
            "HTTP {}: {}",
            reqwest::StatusCode::from_u16(status)
                .map(|s| s.to_string())
                .unwrap_or_else(|_| status.to_string()),
            body
        )),
    };
    if matches!(
        error,
        BankProviderError::ReauthRequired | BankProviderError::ProviderUnavailable
    ) {
        tracing::warn!("TrueLayer Data API refused: HTTP {}: {}", status, body);
    }
    error
}

/// Map a failed `/connect/token` refresh to a [`BankProviderError`].
///
/// `400 invalid_grant` means the consent behind the refresh token has lapsed
/// (usually the 90-day limit), so the user has to reconnect. Any other
/// 400/401 is treated as an expired token too (the connection is deactivated
/// either way); 5xx is transient.
pub fn classify_token_refresh_error(status: u16, body: &str) -> BankProviderError {
    let code = serde_json::from_str::<TrueLayerErrorResponse>(body)
        .ok()
        .and_then(|e| e.error);

    match (status, code.as_deref()) {
        (400, Some("invalid_grant")) => {
            tracing::warn!("TrueLayer token refresh refused: HTTP {}: {}", status, body);
            BankProviderError::ReauthRequired
        }
        (400 | 401, _) => BankProviderError::TokenExpired,
        (500..=599, _) => BankProviderError::ProviderUnavailable,
        _ => BankProviderError::AuthenticationFailed(format!(
            "Token refresh failed: HTTP {}: {}",
            status, body
        )),
    }
}

/// The consent expiry in a `GET /data/v1/me` response, if it names one.
pub fn parse_consent_expiry(body: &serde_json::Value) -> Option<DateTime<Utc>> {
    let raw = body.pointer("/results/0/consent_expires_at")?.as_str()?;
    let parsed = DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        // Without an offset the time is UTC.
        .or_else(|_| {
            NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f").map(|dt| dt.and_utc())
        });
    if parsed.is_err() {
        tracing::warn!("Unreadable TrueLayer consent expiry: {}", raw);
    }
    parsed.ok()
}

#[async_trait]
impl BankProvider for TrueLayerProvider {
    fn provider_type(&self) -> BankProviderType {
        BankProviderType::TrueLayer
    }

    fn generate_auth_url(
        &self,
        state: &str,
        redirect_uri: &str,
    ) -> Result<String, BankProviderError> {
        // Scopes: info (account holder info), accounts (account list),
        // balance (account balances), transactions (transaction history),
        // offline_access (refresh token for long-lived access)
        let scopes = "info accounts balance transactions offline_access";

        // For sandbox: include mock bank for testing
        // For production: omit providers param so TrueLayer shows country selector,
        // letting the user pick their country (UK, Ireland, etc.) and see all available banks
        let auth_url = match self.environment {
            TrueLayerEnvironment::Sandbox => {
                format!(
                    "{}/?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&providers={}",
                    self.environment.auth_url(),
                    urlencoding::encode(&self.client_id),
                    urlencoding::encode(redirect_uri),
                    urlencoding::encode(scopes),
                    urlencoding::encode(state),
                    urlencoding::encode("uk-cs-mock uk-ob-all"),
                )
            }
            TrueLayerEnvironment::Production => {
                // Include all supported Open Banking provider groups for multiple countries
                // This shows a country selector in the auth dialog
                let providers = "uk-ob-all ie-ob-all fr-ob-all de-ob-all es-ob-all it-ob-all nl-ob-all pl-ob-all pt-ob-all";
                format!(
                    "{}/?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&providers={}",
                    self.environment.auth_url(),
                    urlencoding::encode(&self.client_id),
                    urlencoding::encode(redirect_uri),
                    urlencoding::encode(scopes),
                    urlencoding::encode(state),
                    urlencoding::encode(providers),
                )
            }
        };

        Ok(auth_url)
    }

    async fn exchange_code(
        &self,
        code: &str,
        redirect_uri: &str,
    ) -> Result<BankTokens, BankProviderError> {
        tracing::info!(
            "Exchanging TrueLayer authorization code for tokens (url: {}, client_id: {}, redirect_uri: {})",
            self.token_url,
            self.client_id,
            redirect_uri
        );

        let params = [
            ("grant_type", "authorization_code"),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("redirect_uri", redirect_uri),
            ("code", code),
        ];

        let response = self
            .http_client
            .post(&self.token_url)
            .form(&params)
            .send()
            .await
            .map_err(|e| BankProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        tracing::info!("TrueLayer token response: HTTP {}", status);

        if !status.is_success() {
            let body = response
                .text()
                .await
                .unwrap_or_else(|_| "Failed to read response body".to_string());
            return Err(BankProviderError::AuthenticationFailed(format!(
                "Token exchange failed: HTTP {}: {}",
                status, body
            )));
        }

        read_tokens(response).await
    }

    async fn refresh_token(&self, refresh_token: &str) -> Result<BankTokens, BankProviderError> {
        tracing::info!("Refreshing TrueLayer access token");

        let params = [
            ("grant_type", "refresh_token"),
            ("client_id", &self.client_id),
            ("client_secret", &self.client_secret),
            ("refresh_token", refresh_token),
        ];

        let response = self
            .http_client
            .post(&self.token_url)
            .form(&params)
            .send()
            .await
            .map_err(|e| BankProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        if !status.is_success() {
            let body = response
                .text()
                .await
                .unwrap_or_else(|_| "Failed to read response body".to_string());
            return Err(classify_token_refresh_error(status.as_u16(), &body));
        }

        read_tokens(response).await
    }

    async fn generate_reauth_url(
        &self,
        refresh_token: &str,
        state: &str,
        redirect_uri: &str,
    ) -> Result<String, BankProviderError> {
        // POST /v1/reauthuri (UK banks only): a direct link to the bank that
        // keeps the connection's accounts. It works before expiry and for
        // about 90 days after; outside that TrueLayer refuses and the caller
        // falls back to the first-time flow.
        let body = serde_json::json!({
            "response_type": "code",
            "refresh_token": refresh_token,
            "redirect_uri": redirect_uri,
            "state": state,
        });

        let response = self
            .http_client
            .post(&self.reauth_url)
            .json(&body)
            .send()
            .await
            .map_err(|e| BankProviderError::NetworkError(e.to_string()))?;

        let status = response.status();
        if !status.is_success() {
            let text = response
                .text()
                .await
                .unwrap_or_else(|_| "Failed to read response body".to_string());
            return Err(BankProviderError::ApiError(format!(
                "Reauth link refused: HTTP {}: {}",
                status, text
            )));
        }

        #[derive(Deserialize)]
        struct ReauthUriResponse {
            result: Option<String>,
        }
        let answer: ReauthUriResponse = read_answer(response, "reconnect").await?;
        answer.result.filter(|u| !u.is_empty()).ok_or_else(|| {
            BankProviderError::InvalidResponse("TrueLayer's reconnect answer held no link".into())
        })
    }

    async fn fetch_consent_expiry(
        &self,
        access_token: &str,
    ) -> Result<Option<DateTime<Utc>>, BankProviderError> {
        let body: serde_json::Value = self
            .authenticated_get(access_token, &self.data_url("/me"), "consent")
            .await?;
        Ok(parse_consent_expiry(&body))
    }

    async fn fetch_accounts(
        &self,
        access_token: &str,
    ) -> Result<Vec<BankAccount>, BankProviderError> {
        let url = self.data_url("/accounts");
        tracing::info!("Fetching TrueLayer accounts from {}", url);

        let wrapper: TrueLayerResultsWrapper<TrueLayerAccount> = self
            .authenticated_get(access_token, &url, "accounts")
            .await?;

        let accounts = wrapper
            .results
            .into_iter()
            .map(|a| {
                let (account_number, sort_code) = match a.account_number {
                    Some(an) => (an.number, an.sort_code),
                    None => (None, None),
                };

                BankAccount {
                    account_id: a.account_id,
                    display_name: a.display_name.unwrap_or_else(|| "Unknown".to_string()),
                    account_type: a.account_type.unwrap_or_else(|| "UNKNOWN".to_string()),
                    currency: a.currency.unwrap_or_else(|| "GBP".to_string()),
                    account_number,
                    sort_code,
                }
            })
            .collect();

        Ok(accounts)
    }

    async fn fetch_transactions(
        &self,
        access_token: &str,
        account_id: &str,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<BankTransaction>, BankProviderError> {
        let url = format!(
            "{}?from={}&to={}",
            self.data_url(&format!("/accounts/{}/transactions", account_id)),
            from.format("%Y-%m-%dT%H:%M:%SZ"),
            to.format("%Y-%m-%dT%H:%M:%SZ"),
        );
        tracing::info!("Fetching TrueLayer transactions from {}", url);

        let wrapper: TrueLayerResultsWrapper<TrueLayerTransaction> = self
            .authenticated_get(access_token, &url, "transactions")
            .await?;

        Ok(wrapper.results.into_iter().map(Into::into).collect())
    }

    async fn fetch_pending_transactions(
        &self,
        access_token: &str,
        account_id: &str,
    ) -> Result<Vec<BankTransaction>, BankProviderError> {
        let url = self.data_url(&format!("/accounts/{}/transactions/pending", account_id));
        tracing::info!("Fetching TrueLayer pending transactions from {}", url);

        let wrapper: TrueLayerResultsWrapper<TrueLayerTransaction> = self
            .authenticated_get(access_token, &url, "pending payments")
            .await?;

        Ok(wrapper.results.into_iter().map(Into::into).collect())
    }

    async fn fetch_balance(
        &self,
        access_token: &str,
        account_id: &str,
    ) -> Result<BankBalance, BankProviderError> {
        let url = self.data_url(&format!("/accounts/{}/balance", account_id));
        tracing::info!("Fetching TrueLayer balance from {}", url);

        let wrapper: TrueLayerResultsWrapper<TrueLayerBalance> = self
            .authenticated_get(access_token, &url, "balance")
            .await?;

        let balance = wrapper.results.into_iter().next().ok_or_else(|| {
            BankProviderError::InvalidResponse("No balance data returned".to_string())
        })?;

        let updated_at = balance
            .update_timestamp
            .and_then(|ts| DateTime::parse_from_rfc3339(&ts).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(Utc::now);

        let cents = |amount: f64| {
            BigDecimal::from_str(&format!("{:.2}", amount)).unwrap_or_else(|_| BigDecimal::from(0))
        };

        Ok(BankBalance {
            current: cents(balance.current),
            available: balance.available.map(cents),
            overdraft: balance.overdraft.map(cents),
            currency: balance.currency,
            updated_at,
        })
    }
}
