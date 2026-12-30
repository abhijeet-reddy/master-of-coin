pub mod balances;
pub mod splitpro;
pub mod splitwise;
pub mod stub;
pub mod superjson;
pub mod types;

pub use balances::{CurrencyAmount, SharedExpense};
pub use splitpro::SplitProProvider;
pub use splitwise::SplitwiseProvider;
pub use stub::StubSplitProvider;
pub use types::{
    CreateExternalExpense, CreateExternalGroup, ExpensePage, ExpenseUser, ExternalExpenseDetail,
    ExternalExpenseResult, ExternalExpenseUser, ExternalGroup, ExternalGroupMember,
    SplitProviderError, UpdateExternalExpense,
};

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::models::SplitProvider as SplitProviderModel;
use crate::services::http_clients::ProviderClients;
use crate::types::SplitProviderType;
use crate::utils::encryption;

/// Build the canonical registry of **all** split-provider implementations.
///
/// Both the API server (`SplitSyncService`) and the background worker must use
/// this single function so that every provider type stored in the database is
/// guaranteed to have a matching runtime implementation.
///
/// To add a new provider:
/// 1. Create the module under `split_provider/`
/// 2. Implement the `SplitProvider` trait
/// 3. Register it here — no other file needs to change.
pub fn all_providers(
    clients: &ProviderClients,
) -> HashMap<SplitProviderType, Arc<dyn SplitProvider>> {
    let mut providers: HashMap<SplitProviderType, Arc<dyn SplitProvider>> = HashMap::new();

    let splitwise = Arc::new(SplitwiseProvider::new(clients.splitwise.clone()));
    providers.insert(splitwise.provider_type(), splitwise);

    let splitpro = Arc::new(SplitProProvider::new(clients.splitpro.clone()));
    providers.insert(splitpro.provider_type(), splitpro);

    providers
}

/// Web link to an expense on the provider it was synced to, or `None` when it can't be
/// built.
///
/// SplitPro is self-hosted, so it links to `splitpro_public_url`. Without one it links to
/// the address in the stored credentials, which is the one this server calls and may not
/// open in a browser (#212).
pub fn expense_url(
    provider: &SplitProviderModel,
    external_expense_id: &str,
    splitpro_public_url: Option<&str>,
) -> Option<String> {
    match provider.provider_type {
        SplitProviderType::Splitwise => Some(format!(
            "https://www.splitwise.com/expenses/{}",
            external_expense_id
        )),
        SplitProviderType::SplitPro => {
            if let Some(public_url) = splitpro_public_url {
                return Some(SplitProProvider::expense_url(
                    public_url,
                    external_expense_id,
                ));
            }
            let encrypted = provider.credentials.get("encrypted")?.as_str()?;
            let credentials = encryption::decrypt_credentials(encrypted)
                .inspect_err(|e| {
                    tracing::warn!("No expense link for provider {}: {}", provider.id, e);
                })
                .ok()?;
            let base_url = SplitProProvider::get_base_url(&credentials).ok()?;
            Some(SplitProProvider::expense_url(
                &base_url,
                external_expense_id,
            ))
        }
    }
}

/// Trait for split provider implementations (Splitwise, SplitPro, etc.)
///
/// This trait defines the interface that all split providers must implement
/// to sync transaction splits to external platforms.
#[async_trait]
pub trait SplitProvider: Send + Sync {
    /// Provider type identifier
    fn provider_type(&self) -> SplitProviderType;

    /// Refuse an expense this provider can't hold, before anything is sent.
    ///
    /// Creates and updates apply it themselves. It is separate so that a rehearsal, which
    /// sends nothing, refuses the same expenses.
    fn check_supported(&self, _request: &CreateExternalExpense) -> Result<(), SplitProviderError> {
        Ok(())
    }

    /// Whether [`Self::undelete_expense`] can work at all on this provider.
    fn can_undelete(&self) -> bool {
        true
    }

    /// Create an expense on the external platform
    ///
    /// # Arguments
    ///
    /// * `credentials` - Provider-specific credentials (OAuth tokens, API keys, etc.)
    /// * `request` - Expense details including all users involved
    ///
    /// # Returns
    ///
    /// External expense ID and optional URL on success
    ///
    /// # Errors
    ///
    /// Returns `SplitProviderError` if:
    /// - Authentication fails or token is expired
    /// - API request fails
    /// - Rate limit is exceeded
    /// - Network error occurs
    async fn create_expense(
        &self,
        credentials: &Value,
        request: CreateExternalExpense,
    ) -> Result<ExternalExpenseResult, SplitProviderError>;

    /// Update an existing expense on the external platform
    ///
    /// # Arguments
    ///
    /// * `credentials` - Provider-specific credentials
    /// * `external_expense_id` - ID of the expense on the external platform
    /// * `request` - Updated expense details
    ///
    /// # Errors
    ///
    /// Returns `SplitProviderError` if:
    /// - Authentication fails
    /// - Expense not found
    /// - API request fails
    async fn update_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
        request: UpdateExternalExpense,
    ) -> Result<ExternalExpenseResult, SplitProviderError>;

    /// Delete an expense from the external platform
    ///
    /// # Arguments
    ///
    /// * `credentials` - Provider-specific credentials
    /// * `external_expense_id` - ID of the expense to delete
    ///
    /// # Errors
    ///
    /// Returns `SplitProviderError` if:
    /// - Authentication fails
    /// - Expense not found
    /// - API request fails
    async fn delete_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<(), SplitProviderError>;

    /// Bring back an expense this client deleted earlier, keeping its id and history.
    ///
    /// Restoring a soft-deleted transaction calls this first. A provider that has no
    /// undelete returns `SplitProviderError::NotSupported`, and the caller then creates
    /// a new expense and re-points its sync records at the new id instead.
    ///
    /// # Errors
    ///
    /// Returns `SplitProviderError::NotSupported` when the provider cannot undelete,
    /// or any other variant when the call itself failed.
    async fn undelete_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<(), SplitProviderError>;

    /// Get expenses from the external platform, filtered by date range and friend
    ///
    /// # Arguments
    ///
    /// * `credentials` - Provider-specific credentials
    /// * `friend_id` - External user ID of the friend to filter expenses for
    /// * `dated_after` - Only return expenses dated after this date (ISO format)
    /// * `dated_before` - Only return expenses dated before this date (ISO format)
    /// * `limit` - Maximum number of expenses to return
    /// * `offset` - How many expenses to skip; to read on, pass `next_offset` of the page before
    ///
    /// # Returns
    ///
    /// One page of external expenses with user details
    async fn get_expenses(
        &self,
        credentials: &Value,
        friend_id: Option<&str>,
        dated_after: Option<&str>,
        dated_before: Option<&str>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<ExpensePage, SplitProviderError>;

    /// Get a single expense by its external ID
    ///
    /// # Arguments
    ///
    /// * `credentials` - Provider-specific credentials
    /// * `external_expense_id` - The ID of the expense on the external platform
    ///
    /// # Returns
    ///
    /// The expense details, or None if not found/deleted
    async fn get_expense_by_id(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<Option<ExternalExpenseDetail>, SplitProviderError>;

    /// Get an expense that was deleted, as it was, to show what an undelete brings back.
    ///
    /// `None` when it is not deleted, or when the provider does not say.
    async fn get_deleted_expense(
        &self,
        _credentials: &Value,
        _external_expense_id: &str,
    ) -> Result<Option<ExternalExpenseDetail>, SplitProviderError> {
        Ok(None)
    }

    /// List the groups that exist on the external platform, with their members.
    ///
    /// A MOC split group maps onto one of these, so the owner picks the mapping from
    /// this list, and the push path validates every MOC member against the returned
    /// member list before sending an expense.
    ///
    /// Unlike friend listing (which is done with raw `reqwest` straight from
    /// `handlers/split_providers.rs`), group listing has to live on the trait: the
    /// pre-push membership check runs inside `SplitSyncService`, which only reaches
    /// providers through this interface, and the integration tests need a stub seam.
    ///
    /// # Returns
    ///
    /// Every group the credentials can see, including the owner in `members`.
    ///
    /// # Errors
    ///
    /// Returns `SplitProviderError::NotSupported` when the provider has no group
    /// concept this client can read. That is a permanent answer, not a failure, and
    /// callers must treat it as "no mapping is possible here" rather than retrying.
    async fn get_groups(
        &self,
        credentials: &Value,
    ) -> Result<Vec<ExternalGroup>, SplitProviderError>;

    /// What each of these friends owes the user, per currency; negative when the user owes
    /// them (#328).
    ///
    /// An empty list means settled. A friend the provider gives no balance for is left out,
    /// so that "not known" is never read as 0.
    async fn get_friend_balances(
        &self,
        credentials: &Value,
        friend_ids: &[String],
    ) -> Result<HashMap<String, Vec<CurrencyAmount>>, SplitProviderError>;

    /// Every expense between the user and this friend, repayments included, whatever its date.
    async fn get_shared_expenses(
        &self,
        credentials: &Value,
        friend_id: &str,
    ) -> Result<Vec<SharedExpense>, SplitProviderError>;

    /// One expense as [`Self::get_shared_expenses`] gives it, with an amount of 0 when it
    /// changes nothing between the two. `None` when it is gone.
    async fn get_shared_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
        friend_id: &str,
    ) -> Result<Option<SharedExpense>, SplitProviderError>;

    /// Create a group with these members and the user, and return it as the provider has it.
    ///
    /// The members see it. Like every write it has no default here, so that the wrappers
    /// that list and guard writes (#114) cannot miss it.
    ///
    /// # Errors
    ///
    /// Returns `SplitProviderError::NotSupported` when this client cannot create groups.
    async fn create_group(
        &self,
        credentials: &Value,
        request: CreateExternalGroup,
    ) -> Result<ExternalGroup, SplitProviderError>;

    /// Validate that credentials are still valid
    ///
    /// # Arguments
    ///
    /// * `credentials` - Provider-specific credentials to validate
    ///
    /// # Returns
    ///
    /// `true` if credentials are valid, `false` otherwise
    async fn validate_credentials(&self, credentials: &Value) -> Result<bool, SplitProviderError>;

    /// Refresh credentials if needed (e.g., OAuth token refresh)
    ///
    /// # Arguments
    ///
    /// * `credentials` - Current credentials that may need refreshing
    ///
    /// # Returns
    ///
    /// New credentials if refresh was needed and successful, `None` if no refresh needed
    ///
    /// # Errors
    ///
    /// Returns `SplitProviderError` if refresh fails
    async fn refresh_credentials(
        &self,
        credentials: &Value,
    ) -> Result<Option<Value>, SplitProviderError>;
}
