use chrono::{DateTime, NaiveDate, Utc};
use diesel::{Identifiable, Insertable, Queryable, Selectable};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::holding::StartUnitsRequest;
use crate::schema::accounts;
use crate::types::{AccountType, CurrencyCode, ValueMethod};

#[derive(Debug, Clone, Serialize, Deserialize, Queryable, Selectable, Identifiable)]
#[diesel(table_name = accounts)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct Account {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    #[diesel(column_name = type_)]
    pub account_type: AccountType,
    pub currency: CurrencyCode,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Set when the account is archived. NULL means active.
    pub archived_at: Option<DateTime<Utc>>,
}

impl Account {
    /// An account is active until it is archived.
    pub fn is_active(&self) -> bool {
        self.archived_at.is_none()
    }
}

#[derive(Debug, Insertable)]
#[diesel(table_name = accounts)]
pub struct NewAccount {
    pub user_id: Uuid,
    pub name: String,
    #[diesel(column_name = type_)]
    pub account_type: AccountType,
    pub currency: CurrencyCode,
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateAccount {
    pub name: String,
    pub account_type: AccountType,
    pub currency: CurrencyCode,
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateAccount {
    pub name: Option<String>,
    pub account_type: Option<AccountType>,
    pub currency: Option<CurrencyCode>,
    pub notes: Option<String>,
}

// Request DTOs
#[derive(Debug, Deserialize, validator::Validate)]
pub struct CreateAccountRequest {
    #[validate(length(min = 1, max = 100))]
    pub name: String,
    pub account_type: AccountType,
    pub currency: Option<CurrencyCode>,
    pub initial_balance: Option<f64>,
    #[validate(length(max = 500))]
    pub notes: Option<String>,
    /// Investment accounts only: value it by units x market price, starting with these.
    #[serde(default)]
    pub units: Option<StartUnitsRequest>,
}

#[derive(Debug, Deserialize, validator::Validate)]
pub struct UpdateAccountRequest {
    #[validate(length(min = 1, max = 100))]
    pub name: Option<String>,
    pub account_type: Option<AccountType>,
    pub currency: Option<CurrencyCode>,
    pub is_active: Option<bool>,
    #[validate(length(max = 500))]
    pub notes: Option<String>,
}

/// Request to manually set the balance of an investment account.
/// The server calculates the difference between the current balance and the
/// requested balance, then creates an adjustment transaction if needed.
#[derive(Debug, Deserialize, validator::Validate)]
pub struct SetBalanceRequest {
    /// The new total balance for the account
    pub balance: f64,
}

// Response DTOs
#[derive(Debug, Serialize, Deserialize)]
pub struct AccountResponse {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub account_type: AccountType,
    pub currency: CurrencyCode,
    pub balance: f64,
    /// Derived: `archived_at IS NULL`.
    pub is_active: bool,
    pub archived_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub notes: Option<String>,
    /// How `balance` is worked out.
    pub value_method: ValueMethod,
    /// The day the account was first valued by units. From then on its history comes from
    /// `/accounts/:id/value-history`, not from its transactions.
    pub valued_since: Option<NaiveDate>,
    /// Day of the oldest market price in `balance`.
    pub price_day: Option<NaiveDate>,
    /// A newer price should have arrived by now.
    pub price_old: bool,
}

/// Query parameters for `GET /accounts`.
#[derive(Debug, Default, Deserialize)]
pub struct ListAccountsQuery {
    /// Include archived accounts (default false).
    #[serde(default)]
    pub include_archived: bool,
}

/// Query parameters for `GET /accounts/summary`
#[derive(Debug, Deserialize)]
pub struct AccountsSummaryQuery {
    /// Currency to convert into. Default: the user's default currency.
    pub currency: Option<CurrencyCode>,
}
