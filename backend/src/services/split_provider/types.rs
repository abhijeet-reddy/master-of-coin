use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::SplitProviderType;

/// External expense with user shares (returned from search/get)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalExpenseDetail {
    /// ID of the expense on the external platform
    pub external_expense_id: String,
    /// Description/title
    pub description: String,
    /// Total cost as string
    pub cost: String,
    /// Currency code
    pub currency_code: String,
    /// Date of the expense
    pub date: String,
    /// Users involved with their shares
    pub users: Vec<ExternalExpenseUser>,
    /// Provider that owns this expense (e.g. Splitwise, SplitPro).
    /// Populated by the drift detection service; defaults to Splitwise when
    /// constructed by individual provider implementations.
    #[serde(default)]
    pub provider_type: SplitProviderType,
}

/// One page of a provider's expense list
#[derive(Debug, Clone, Default)]
pub struct ExpensePage {
    /// The expenses that can be used; deleted ones are left out
    pub expenses: Vec<ExternalExpenseDetail>,
    /// The ids of everything the provider listed on this page, deleted ones included
    pub listed_ids: Vec<String>,
    /// The offset to ask for next, `None` at the end of the list
    pub next_offset: Option<u32>,
}

impl ExpensePage {
    /// Cut a page out of the full list, for a provider that can only send all of it.
    pub fn cut_from(
        all: Vec<ExternalExpenseDetail>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Self {
        let start = offset.unwrap_or(0);
        let end = limit.map_or(u32::MAX, |limit| start.saturating_add(limit));
        let next_offset = ((end as usize) < all.len()).then_some(end);
        let expenses: Vec<_> = all
            .into_iter()
            .skip(start as usize)
            .take((end - start) as usize)
            .collect();
        Self {
            listed_ids: expenses
                .iter()
                .map(|expense| expense.external_expense_id.clone())
                .collect(),
            expenses,
            next_offset,
        }
    }
}

/// User in an external expense (with names for display)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalExpenseUser {
    pub external_user_id: String,
    pub first_name: String,
    pub last_name: String,
    pub paid_share: String,
    pub owed_share: String,
}

/// Request to create an expense on an external platform
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateExternalExpense {
    /// Transaction description/title
    pub description: String,
    /// Total transaction amount as string (e.g., "100.00")
    pub cost: String,
    /// Currency code (e.g., "USD", "EUR")
    pub currency_code: String,
    /// Transaction date
    pub date: DateTime<Utc>,
    /// Optional group ID (Splitwise-specific)
    pub group_id: Option<i64>,
    /// All users involved in the expense (payer + owed users)
    pub users: Vec<ExpenseUser>,
    /// Optional notes
    pub notes: Option<String>,
}

/// User involved in an expense
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpenseUser {
    /// External user ID on the platform (e.g., Splitwise user ID)
    pub external_user_id: String,
    /// Amount this user paid (e.g., "100.00")
    pub paid_share: String,
    /// Amount this user owes (e.g., "30.00")
    pub owed_share: String,
}

/// Request to update an expense on an external platform
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateExternalExpense {
    /// Updated description
    pub description: Option<String>,
    /// Updated total cost
    pub cost: Option<String>,
    /// Currency of `cost` and of every share. `None` leaves the expense's own.
    pub currency_code: Option<String>,
    /// Updated date
    pub date: Option<DateTime<Utc>>,
    /// Group the expense belongs to, when the transaction is in a split group.
    ///
    /// `None` means "leave the provider's own grouping alone": Splitwise omits the
    /// parameter (an omitted `group_id` does not change the expense's group), and
    /// SplitPro sends `groupId: null`, which is what it has always sent.
    ///
    /// Without this field an edit could not carry the group, and SplitPro's
    /// hardcoded `groupId: null` moved a grouped expense OUT of its group on every
    /// edit — and the update path re-pushes unconditionally.
    pub group_id: Option<i64>,
    /// Move the expense OUT of the group it is in (#111). Only set when `group_id` is
    /// `None` and MOC itself last pushed the expense into a group, so an expense that
    /// was grouped by hand on the provider is never touched.
    ///
    /// Splitwise sends `group_id=0` (its "non-group expenses" bucket). SplitPro needs
    /// nothing extra: its edit replaces the whole expense and already sends
    /// `groupId: null` for an ungrouped transaction.
    #[serde(default)]
    pub remove_from_group: bool,
    /// Updated users list (if provided, replaces all users)
    pub users: Option<Vec<ExpenseUser>>,
    /// Updated notes
    pub notes: Option<String>,
}

/// A group that exists on the external platform (e.g. a Splitwise group).
///
/// MOC split groups MAP onto these rather than shadowing them, so the expense lands
/// in the group the owner already shares with those people.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalGroup {
    /// ID of the group on the external platform, as a string for storage symmetry
    /// with `person_split_configs.external_user_id`
    pub external_group_id: String,
    /// Group name as shown on the provider
    pub name: String,
    /// Everyone in the group, including the owner themselves
    pub members: Vec<ExternalGroupMember>,
}

/// A member of an external group
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalGroupMember {
    pub external_user_id: String,
    pub first_name: String,
    pub last_name: String,
}

/// Request to create a group on an external platform
#[derive(Debug, Clone, Serialize)]
pub struct CreateExternalGroup {
    pub name: String,
    /// Everyone in it except the user, whom the provider adds. The names are ours and are
    /// only for describing the request: providers know the members by id.
    pub members: Vec<ExternalGroupMember>,
}

impl ExternalGroupMember {
    /// Their name on the provider, or their id there when they have none.
    pub fn display_name(&self) -> String {
        let name = format!("{} {}", self.first_name.trim(), self.last_name.trim());
        match name.trim() {
            "" => format!("User {}", self.external_user_id),
            name => name.to_string(),
        }
    }
}

/// Result of creating/updating an expense
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalExpenseResult {
    /// ID of the expense on the external platform
    pub external_expense_id: String,
    /// Optional URL to view the expense
    pub external_url: Option<String>,
}

/// Errors that can occur when interacting with split providers
#[derive(Debug, Error)]
pub enum SplitProviderError {
    #[error("Authentication failed: {0}")]
    AuthenticationFailed(String),

    #[error("Access token expired")]
    TokenExpired,

    #[error("Rate limit exceeded. Retry after: {0:?}")]
    RateLimited(Option<DateTime<Utc>>),

    #[error("Resource not found: {0}")]
    NotFound(String),

    #[error("API error: {0}")]
    ApiError(String),

    #[error("Network error: {0}")]
    NetworkError(String),

    #[error("Invalid response from provider: {0}")]
    InvalidResponse(String),

    #[error("Configuration error: {0}")]
    ConfigurationError(String),

    /// The provider has no equivalent of the requested capability.
    ///
    /// Distinct from `ApiError`: it is a permanent property of the provider, not a
    /// failed call, so it must never be retried and must not be reported as an
    /// outage.
    #[error("Not supported by this provider: {0}")]
    NotSupported(String),

    /// The user confirmed a list of external writes and this was not on it (#114).
    /// Nothing was sent.
    #[error(
        "Not sent: this was not on the list you confirmed, because something changed in \
         between. Sync it again to see what it changes now"
    )]
    NotConfirmed,
}

impl SplitProviderError {
    /// Check if this error is retryable
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            SplitProviderError::NetworkError(_)
                | SplitProviderError::RateLimited(_)
                | SplitProviderError::TokenExpired
        )
    }

    /// Whether a create that failed with this error may still have saved the expense:
    /// the request was sent, and the answer was lost or does not rule it out (#240).
    pub fn may_have_saved(&self) -> bool {
        matches!(
            self,
            SplitProviderError::NetworkError(_)
                | SplitProviderError::ApiError(_)
                | SplitProviderError::InvalidResponse(_)
        )
    }

    /// Check if this error requires re-authentication
    pub fn requires_reauth(&self) -> bool {
        matches!(
            self,
            SplitProviderError::AuthenticationFailed(_) | SplitProviderError::TokenExpired
        )
    }
}
