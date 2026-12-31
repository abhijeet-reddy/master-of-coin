use chrono::{DateTime, Duration, Utc};
use diesel::{Identifiable, Insertable, Queryable, Selectable};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::schema::bank_providers;
use crate::types::BankProviderType;

/// How long before the bank's consent lapses the user is asked to reconnect.
pub const RECONNECT_WARNING_DAYS: i64 = 7;

// --- Database models ---

#[derive(Debug, Clone, Serialize, Deserialize, Queryable, Selectable, Identifiable)]
#[diesel(table_name = bank_providers)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct BankProviderRecord {
    pub id: Uuid,
    pub user_id: Uuid,
    pub account_id: Uuid,
    pub provider_type: BankProviderType,
    pub credentials: serde_json::Value,
    pub external_account_id: Option<String>,
    pub is_active: bool,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Set when the user disconnects. NULL while connected, and when consent
    /// expired (`is_active = false` with no `disconnected_at`).
    pub disconnected_at: Option<DateTime<Utc>>,
    /// Bumped on every credential change; worker writes are conditional on it.
    pub credentials_version: i32,
    /// When the bank's consent lapses. NULL until the provider has reported it.
    pub consent_expires_at: Option<DateTime<Utc>>,
}

impl BankProviderRecord {
    /// A working connection whose consent lapses within
    /// [`RECONNECT_WARNING_DAYS`] (or just did, before a sync noticed).
    pub fn reconnect_due(&self, now: DateTime<Utc>) -> bool {
        self.is_active
            && self
                .consent_expires_at
                .is_some_and(|at| at <= now + Duration::days(RECONNECT_WARNING_DAYS))
    }
}

#[derive(Debug, Insertable)]
#[diesel(table_name = bank_providers)]
pub struct NewBankProvider {
    pub user_id: Uuid,
    pub account_id: Uuid,
    pub provider_type: BankProviderType,
    pub credentials: serde_json::Value,
    pub external_account_id: Option<String>,
    pub is_active: bool,
}

// --- Request DTOs ---

/// Query params for GET /api/v1/bank-providers/:provider_type/auth-url
#[derive(Debug, Deserialize, Validate)]
pub struct BankAuthUrlRequest {
    pub account_id: Uuid,
}

/// Request body for POST /api/v1/bank-providers/:id/sync
#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
pub struct BankSyncRequest {
    pub from_date: Option<DateTime<Utc>>,
    pub to_date: Option<DateTime<Utc>>,
}

/// Request body for POST /api/v1/bank-providers/sync/:job_id/import
#[derive(Debug, Deserialize, Validate)]
pub struct BankSyncImportRequest {
    /// External transaction IDs to import
    #[validate(length(min = 1, message = "At least one transaction must be selected"))]
    pub transaction_ids: Vec<String>,
}

/// Request body for PUT /api/v1/bank-providers/:id/link-account
#[derive(Debug, Deserialize, Validate)]
pub struct LinkExternalAccountRequest {
    #[validate(length(min = 1, max = 255))]
    pub external_account_id: String,
}

// --- Response DTOs ---

/// Response for bank provider endpoints (credentials excluded for security)
#[derive(Debug, Serialize, Deserialize)]
pub struct BankProviderResponse {
    pub id: Uuid,
    pub user_id: Uuid,
    pub account_id: Uuid,
    pub provider_type: BankProviderType,
    pub external_account_id: Option<String>,
    pub is_active: bool,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Set when the user disconnected; NULL when connected or when consent expired.
    pub disconnected_at: Option<DateTime<Utc>>,
    /// When the bank's consent lapses; NULL when not known.
    pub consent_expires_at: Option<DateTime<Utc>>,
    /// Still connected, but the consent lapses soon: ask the user to reconnect.
    pub reconnect_due: bool,
    // Note: credentials are never exposed in responses for security
}

impl From<BankProviderRecord> for BankProviderResponse {
    fn from(record: BankProviderRecord) -> Self {
        let reconnect_due = record.reconnect_due(Utc::now());
        Self {
            id: record.id,
            user_id: record.user_id,
            account_id: record.account_id,
            provider_type: record.provider_type,
            external_account_id: record.external_account_id,
            is_active: record.is_active,
            last_sync_at: record.last_sync_at,
            created_at: record.created_at,
            updated_at: record.updated_at,
            disconnected_at: record.disconnected_at,
            consent_expires_at: record.consent_expires_at,
            reconnect_due,
        }
    }
}

/// Response for GET /api/v1/bank-providers/:provider_type/auth-url
#[derive(Debug, Serialize)]
pub struct BankAuthUrlResponse {
    pub auth_url: String,
    pub state: String,
}

/// Response for GET /api/v1/bank-providers/:id/balance
#[derive(Debug, Serialize, Deserialize)]
pub struct BankBalanceResponse {
    pub current: String,
    pub available: Option<String>,
    pub currency: String,
    /// When the bank data was read. TrueLayer may answer from a cache for up to an hour.
    pub updated_at: DateTime<Utc>,
    pub pending: BankPending,
    pub comparison: BankComparison,
}

/// Whether the bank told us about its pending payments
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PendingStatus {
    Available,
    /// This bank never shares them.
    Unsupported,
    /// They could not be read this time.
    Failed,
}

/// The payments the bank has not settled yet
#[derive(Debug, Serialize, Deserialize)]
pub struct BankPending {
    pub status: PendingStatus,
    /// NULL unless `status` is AVAILABLE, so "not known" never reads as "none".
    pub count: Option<usize>,
    /// NULL when not known, or when a payment is in another currency than the balance.
    pub total: Option<String>,
    /// Newest first. NULL when not known, or when the API key may not read transactions.
    pub payments: Option<Vec<PendingPayment>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PendingPayment {
    pub title: String,
    pub amount: String,
    pub currency: String,
    pub date: DateTime<Utc>,
    /// The transaction in the ledger that already is this payment
    pub ledger_transaction: Option<LedgerMatch>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LedgerMatch {
    pub id: Uuid,
    pub title: String,
}

/// How the ledger and the bank compare without the pending payments
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ComparisonStatus {
    InSync,
    Different,
    /// The bank's figures don't tell whether its balance counts the pending payments.
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BankComparison {
    pub ledger: String,
    /// Bank minus ledger, without the pending payments. For UNCERTAIN it is the plain
    /// difference between the two balances.
    pub difference: String,
    pub status: ComparisonStatus,
    /// UNCERTAIN only: the pending payments would account for the whole difference.
    pub explained_by_pending: bool,
}

/// Response for GET /api/v1/bank-providers/:id/accounts (external bank accounts)
#[derive(Debug, Serialize, Deserialize)]
pub struct ExternalBankAccountResponse {
    pub account_id: String,
    pub account_name: String,
    pub account_type: String,
    pub currency: String,
    pub account_number: Option<String>,
    pub sort_code: Option<String>,
}
