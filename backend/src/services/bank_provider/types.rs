use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use thiserror::Error;

/// OAuth tokens returned by a bank provider
#[derive(Debug, Clone)]
pub struct BankTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// When the access token expires
    pub expires_at: Option<DateTime<Utc>>,
}

/// A bank account as returned by the provider
#[derive(Debug, Clone)]
pub struct BankAccount {
    /// Provider-specific account ID
    pub account_id: String,
    /// Display name (e.g., "Current Account")
    pub display_name: String,
    /// Account type (e.g., "TRANSACTION", "SAVINGS")
    pub account_type: String,
    /// ISO 4217 currency code
    pub currency: String,
    /// Account number (if available)
    pub account_number: Option<String>,
    /// Sort code / routing number (if available)
    pub sort_code: Option<String>,
}

/// A transaction as returned by the provider
#[derive(Debug, Clone)]
pub struct BankTransaction {
    /// Provider-specific transaction ID (for deduplication)
    pub transaction_id: String,
    /// Transaction description
    pub description: String,
    /// Transaction amount (negative for debits, positive for credits)
    pub amount: BigDecimal,
    /// ISO 4217 currency code
    pub currency: String,
    /// Transaction date
    pub timestamp: DateTime<Utc>,
    /// "DEBIT" or "CREDIT"
    pub transaction_type: String,
    /// Merchant name (if available)
    pub merchant_name: Option<String>,
    /// Provider-assigned category (if available)
    pub category: Option<String>,
}

/// Balance information as returned by the provider
#[derive(Debug, Clone)]
pub struct BankBalance {
    /// Current balance
    pub current: BigDecimal,
    /// Available balance (may differ from current due to pending transactions)
    pub available: Option<BigDecimal>,
    /// Arranged overdraft limit, which `available` may include
    pub overdraft: Option<BigDecimal>,
    /// ISO 4217 currency code
    pub currency: String,
    /// When this balance was last updated
    pub updated_at: DateTime<Utc>,
}

/// Errors that can occur when interacting with bank providers
#[derive(Debug, Error)]
pub enum BankProviderError {
    #[error("Configuration error: {0}")]
    ConfigurationError(String),

    #[error("Authentication failed: {0}")]
    AuthenticationFailed(String),

    #[error("Token expired — user must re-authenticate")]
    TokenExpired,

    #[error("Rate limit exceeded. Retry after: {0:?}")]
    RateLimited(Option<DateTime<Utc>>),

    #[error("API error: {0}")]
    ApiError(String),

    #[error("Network error: {0}")]
    NetworkError(String),

    #[error("Invalid response from provider: {0}")]
    InvalidResponse(String),

    /// The bank only shares this much history shortly after the user (re)connects
    /// it (TrueLayer `sca_exceeded`). Older transactions need a fresh consent.
    #[error(
        "The bank only shares transactions older than 90 days for a few minutes after you connect it. Sync a shorter range, or reconnect the bank and sync again straight away."
    )]
    HistoryNotAvailable,

    /// The bank rejected the requested date range (TrueLayer `invalid_date_range`).
    #[error("The bank did not accept this date range. Sync a shorter range and try again.")]
    InvalidDateRange,

    /// The bank no longer accepts this connection's consent (expired or
    /// revoked): TrueLayer `403 access_denied` on the Data API, or
    /// `400 invalid_grant` when refreshing. Only the user can fix it, by
    /// reconnecting; retrying never helps.
    #[error("Your bank needs you to confirm access again. Reconnect the bank to keep syncing.")]
    ReauthRequired,

    /// The bank or provider is temporarily unavailable (5xx, e.g. TrueLayer
    /// `503 provider_error`). Retried with backoff; the user is not asked to act.
    #[error("The bank is temporarily unavailable. Try the sync again later.")]
    ProviderUnavailable,

    /// The bank does not offer this data at all (TrueLayer `501
    /// endpoint_not_supported`). Never retried.
    #[error("This bank does not share this information.")]
    NotSupported,
}

impl BankProviderError {
    /// Errors caused by the requested date range. Shown to the user as-is,
    /// never retried and never treated as a partial import.
    pub fn is_date_range_error(&self) -> bool {
        matches!(
            self,
            BankProviderError::HistoryNotAvailable | BankProviderError::InvalidDateRange
        )
    }

    /// The connection's consent is gone and the user must reconnect the bank.
    pub fn is_reauth_required(&self) -> bool {
        matches!(self, BankProviderError::ReauthRequired)
    }

    /// Check if this error is retryable (transient failures)
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            BankProviderError::NetworkError(_)
                | BankProviderError::RateLimited(_)
                | BankProviderError::ProviderUnavailable
        )
    }
}
