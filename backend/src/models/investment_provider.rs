use chrono::{DateTime, Utc};
use diesel::{Identifiable, Insertable, Queryable, Selectable};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::schema::investment_providers;
use crate::types::{InvestmentProviderType, ZerodhaProduct};

// --- Database models ---

#[derive(Debug, Clone, Serialize, Deserialize, Queryable, Selectable, Identifiable)]
#[diesel(table_name = investment_providers)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct InvestmentProviderRecord {
    pub id: Uuid,
    pub user_id: Uuid,
    pub account_id: Uuid,
    pub provider_type: InvestmentProviderType,
    pub credentials: serde_json::Value,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// The brokerage account the key belongs to (see `PortfolioSnapshot`), `None` until a
    /// sync has read it. Never log it or return it from the API.
    pub external_account_ref: Option<String>,
    /// Zerodha only: which of its two products the account follows.
    pub product: Option<ZerodhaProduct>,
    /// Zerodha only: when the units were last read, and what went wrong or was left out.
    pub units_read_at: Option<DateTime<Utc>>,
    pub read_problem: Option<String>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = investment_providers)]
pub struct NewInvestmentProvider {
    pub user_id: Uuid,
    pub account_id: Uuid,
    pub provider_type: InvestmentProviderType,
    pub credentials: serde_json::Value,
    pub is_active: bool,
    pub external_account_ref: Option<String>,
    pub product: Option<ZerodhaProduct>,
}

// --- Request DTOs ---

/// Request body for POST /api/v1/investment-providers
#[derive(Debug, Deserialize, Validate)]
pub struct ConnectInvestmentProviderRequest {
    pub account_id: Uuid,
    pub provider_type: InvestmentProviderType,
    #[validate(length(min = 1, max = 500))]
    pub api_key: String,
    #[validate(length(min = 1, max = 500))]
    pub api_secret: String,
    /// Optional: "live" or "demo". Defaults to "live".
    pub environment: Option<String>,
}

// --- Response DTOs ---

/// Response for GET /api/v1/investment-providers (list) and POST (connect)
#[derive(Debug, Serialize, Deserialize)]
pub struct InvestmentProviderResponse {
    pub id: Uuid,
    pub user_id: Uuid,
    pub account_id: Uuid,
    pub provider_type: InvestmentProviderType,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zerodha: Option<ZerodhaState>,
    // Note: credentials and external_account_ref are never exposed in responses for security
}

/// How far the units of an account that follows Zerodha can be trusted.
#[derive(Debug, Serialize, Deserialize)]
pub struct ZerodhaState {
    pub product: ZerodhaProduct,
    pub units_read_at: Option<DateTime<Utc>>,
    /// What went wrong at the last read, or what it left out.
    pub read_problem: Option<String>,
    /// The session ended, as it does every morning. Units can't be read until the next
    /// sign-in; prices still update.
    pub signed_in: bool,
}

impl InvestmentProviderResponse {
    /// `signed_in` says whether the user's Zerodha session still works.
    pub fn new(record: InvestmentProviderRecord, signed_in: bool) -> Self {
        let zerodha = record.product.map(|product| ZerodhaState {
            product,
            units_read_at: record.units_read_at,
            read_problem: record.read_problem.clone(),
            signed_in,
        });
        Self {
            zerodha,
            ..Self::from(record)
        }
    }
}

impl From<InvestmentProviderRecord> for InvestmentProviderResponse {
    fn from(record: InvestmentProviderRecord) -> Self {
        Self {
            id: record.id,
            user_id: record.user_id,
            account_id: record.account_id,
            provider_type: record.provider_type,
            is_active: record.is_active,
            created_at: record.created_at,
            updated_at: record.updated_at,
            zerodha: None,
        }
    }
}
