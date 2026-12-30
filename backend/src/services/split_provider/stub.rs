//! In-memory [`SplitProvider`] test double.
//!
//! The real providers talk HTTP, so integration tests cannot exercise the matcher
//! (`SplitSyncService::find_split_match` and the sync flow that links or creates
//! expenses) against them. `StubSplitProvider` keeps the expenses it is given and the
//! ones it "creates" in memory, so a test can push a transaction, observe what was
//! created, and then push a second transaction against that same expense list — which
//! is exactly how the already-claimed-expense collision reproduces.
//!
//! Register it with
//! [`SplitSyncService::with_providers`](crate::services::split_sync_service::SplitSyncService::with_providers).
//! It is never part of [`all_providers`](super::all_providers), so production never
//! sees it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use super::SplitProvider;
use super::balances::{CurrencyAmount, PersonShare, SharedExpense, owed_between, parse_amount};
use super::types::{
    CreateExternalExpense, CreateExternalGroup, ExpensePage, ExternalExpenseDetail,
    ExternalExpenseResult, ExternalExpenseUser, ExternalGroup, ExternalGroupMember,
    SplitProviderError, UpdateExternalExpense,
};
use crate::types::SplitProviderType;

/// The user's own id on the stub.
const STUB_USER_ID: &str = "900001";

#[derive(Default)]
struct StubState {
    expenses: Vec<ExternalExpenseDetail>,
    created: Vec<CreateExternalExpense>,
    updated: Vec<String>,
    deleted: Vec<String>,
    next_id: u32,
    groups: Vec<ExternalGroup>,
    groups_supported: bool,
    created_groups: Vec<CreateExternalGroup>,
    /// Every `get_groups` call, successful or not, so a test can count provider reads.
    get_groups_calls: usize,
    /// The `group_id` carried by each `update_expense` call, in order. The expense
    /// detail the stub keeps has no group field (neither does the real
    /// `ExternalExpenseDetail`), so this is the only way a test can prove an edit
    /// preserved the group.
    updated_group_ids: Vec<Option<i64>>,
    /// The `remove_from_group` flag carried by each `update_expense` call, in order.
    updated_removals: Vec<bool>,
    /// Expenses removed by `delete_expense`, kept so `undelete_expense` can bring the
    /// same expense (same id) back, the way Splitwise does.
    trashed: Vec<ExternalExpenseDetail>,
    undeleted: Vec<String>,
    /// When set, `delete_expense` / `undelete_expense` / `create_expense` fail with
    /// this message, so a test can prove a failed provider call stays visible.
    fail_deletes: Option<String>,
    fail_undeletes: Option<String>,
    fail_creates: Option<String>,
    fail_searches: Option<String>,
    /// The offset of every `get_expenses` call, in order.
    searched_offsets: Vec<u32>,
    /// When set, every page `get_expenses` returns is the first one.
    ignore_offsets: bool,
    /// The balances `get_friend_balances` answers with; other friends are left out.
    balances: HashMap<String, Vec<CurrencyAmount>>,
    fail_balances: Option<String>,
    /// When set, `create_expense` stores the expense and THEN fails, like a request
    /// that times out after the provider has already saved it.
    lose_create_responses: bool,
    /// How long `get_expenses` and `create_expense` take. A search answers with what
    /// was there when it started, and a create is saved when its wait ends.
    response_time: Duration,
}

/// Deterministic in-memory split provider for integration tests.
pub struct StubSplitProvider {
    provider_type: SplitProviderType,
    state: Mutex<StubState>,
}

impl StubSplitProvider {
    /// Create a stub that answers for `provider_type` with no expenses.
    ///
    /// Group listing starts UNSUPPORTED, matching `SplitProProvider`. Call
    /// [`seed_group`](Self::seed_group) to make the stub behave like Splitwise.
    pub fn new(provider_type: SplitProviderType) -> Self {
        Self {
            provider_type,
            state: Mutex::new(StubState::default()),
        }
    }

    /// Add an expense that `get_expenses` will offer as a candidate.
    pub fn seed_expense(&self, expense: ExternalExpenseDetail) {
        self.lock().expenses.push(expense);
    }

    /// Drop an expense without recording a delete, as if it had never been saved.
    pub fn take_expense(&self, external_expense_id: &str) {
        self.lock()
            .expenses
            .retain(|e| e.external_expense_id != external_expense_id);
    }

    /// Add a group that `get_groups` will return, and switch group support on.
    ///
    /// Seeding any group makes `get_groups` succeed; without a seed it returns
    /// `NotSupported`, so a test can exercise the SplitPro-shaped path too.
    pub fn seed_group(&self, group: ExternalGroup) {
        let mut state = self.lock();
        state.groups_supported = true;
        state.groups.push(group);
    }

    /// Add members to a group that has already been seeded.
    ///
    /// Lets a test grow the provider-side group after the fact, so a second MOC group
    /// mapped onto the same provider group can be made to validate.
    pub fn add_members_to_group(&self, external_group_id: &str, members: Vec<ExternalGroupMember>) {
        let mut state = self.lock();
        if let Some(group) = state
            .groups
            .iter_mut()
            .find(|group| group.external_group_id == external_group_id)
        {
            group.members.extend(members);
        }
    }

    /// Make `get_groups` succeed while returning no groups.
    ///
    /// Distinct from the default: "this provider has groups and you are in none of
    /// them" is a different situation from "this provider has no group concept".
    pub fn support_groups_with_none(&self) {
        self.lock().groups_supported = true;
    }

    /// The `group_id` carried by each `create_expense` call, in order.
    pub fn created_group_ids(&self) -> Vec<Option<i64>> {
        self.lock().created.iter().map(|c| c.group_id).collect()
    }

    /// The `group_id` carried by each `update_expense` call, in order.
    pub fn updated_group_ids(&self) -> Vec<Option<i64>> {
        self.lock().updated_group_ids.clone()
    }

    /// The `remove_from_group` flag carried by each `update_expense` call, in order.
    pub fn updated_removals(&self) -> Vec<bool> {
        self.lock().updated_removals.clone()
    }

    /// Every expense the stub currently holds (seeded plus created).
    pub fn expenses(&self) -> Vec<ExternalExpenseDetail> {
        self.lock().expenses.clone()
    }

    /// The expense IDs the stub currently holds, in creation order.
    pub fn expense_ids(&self) -> Vec<String> {
        self.lock()
            .expenses
            .iter()
            .map(|e| e.external_expense_id.clone())
            .collect()
    }

    /// The `create_expense` requests the service made, in order.
    pub fn created(&self) -> Vec<CreateExternalExpense> {
        self.lock().created.clone()
    }

    /// How many expenses the service asked the stub to create.
    pub fn created_count(&self) -> usize {
        self.lock().created.len()
    }

    /// The `create_group` requests the service made, in order.
    pub fn created_groups(&self) -> Vec<CreateExternalGroup> {
        self.lock().created_groups.clone()
    }

    /// How many times the service called `get_groups`.
    pub fn get_groups_calls(&self) -> usize {
        self.lock().get_groups_calls
    }

    /// The expense IDs the service asked the stub to update, in order.
    pub fn updated_expense_ids(&self) -> Vec<String> {
        self.lock().updated.clone()
    }

    /// The expense IDs the service asked the stub to delete, in order.
    pub fn deleted_expense_ids(&self) -> Vec<String> {
        self.lock().deleted.clone()
    }

    /// The expense IDs the service asked the stub to undelete, in order.
    pub fn undeleted_expense_ids(&self) -> Vec<String> {
        self.lock().undeleted.clone()
    }

    /// Make every later `delete_expense` fail (`Some(reason)`) or succeed (`None`).
    pub fn fail_deletes(&self, reason: Option<&str>) {
        self.lock().fail_deletes = reason.map(str::to_string);
    }

    /// Make every later `undelete_expense` fail (`Some(reason)`) or succeed (`None`).
    pub fn fail_undeletes(&self, reason: Option<&str>) {
        self.lock().fail_undeletes = reason.map(str::to_string);
    }

    /// Make every later `create_expense` fail (`Some(reason)`) or succeed (`None`).
    pub fn fail_creates(&self, reason: Option<&str>) {
        self.lock().fail_creates = reason.map(str::to_string);
    }

    /// Make every later `get_expenses` fail (`Some(reason)`) or succeed (`None`).
    pub fn fail_searches(&self, reason: Option<&str>) {
        self.lock().fail_searches = reason.map(str::to_string);
    }

    /// Make every later `get_expenses` answer with the first page, whatever the offset.
    pub fn ignore_offsets(&self) {
        self.lock().ignore_offsets = true;
    }

    /// The offset of every `get_expenses` call so far, in order.
    pub fn searched_offsets(&self) -> Vec<u32> {
        self.lock().searched_offsets.clone()
    }

    /// Set what `get_friend_balances` says about a friend, as `(currency, amount)`.
    pub fn set_balance(&self, friend_id: &str, amounts: &[(&str, &str)]) {
        let amounts = amounts
            .iter()
            .map(|(currency, amount)| CurrencyAmount {
                currency_code: currency.to_string(),
                amount: parse_amount(amount).expect("stub balance must be an amount"),
            })
            .collect();
        self.lock().balances.insert(friend_id.to_string(), amounts);
    }

    /// Make every later `get_friend_balances` fail (`Some(reason)`) or succeed (`None`).
    pub fn fail_balances(&self, reason: Option<&str>) {
        self.lock().fail_balances = reason.map(str::to_string);
    }

    /// The user is `900001` in every stub fixture.
    fn shared(
        expense: &ExternalExpenseDetail,
        friend_id: &str,
    ) -> Result<SharedExpense, SplitProviderError> {
        let shares: Vec<PersonShare<'_>> = expense
            .users
            .iter()
            .map(|u| PersonShare {
                user_id: &u.external_user_id,
                paid: &u.paid_share,
                owed: &u.owed_share,
            })
            .collect();
        Ok(SharedExpense {
            external_expense_id: expense.external_expense_id.clone(),
            description: expense.description.clone(),
            date: expense.date.clone(),
            currency_code: expense.currency_code.clone(),
            amount: owed_between(STUB_USER_ID, friend_id, &shares, &[])?,
        })
    }

    /// Make every later `create_expense` save the expense but report a network error.
    pub fn lose_create_responses(&self, lose: bool) {
        self.lock().lose_create_responses = lose;
    }

    /// Make every later search and create take this long, so a test can overlap syncs.
    pub fn respond_after(&self, response_time: Duration) {
        self.lock().response_time = response_time;
    }

    /// The provider's response time; no await at all when it is zero.
    async fn wait_to_respond(&self) {
        let response_time = self.lock().response_time;
        if !response_time.is_zero() {
            tokio::time::sleep(response_time).await;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, StubState> {
        self.state.lock().expect("stub provider mutex poisoned")
    }
}

#[async_trait]
impl SplitProvider for StubSplitProvider {
    fn provider_type(&self) -> SplitProviderType {
        self.provider_type
    }

    async fn create_expense(
        &self,
        _credentials: &Value,
        request: CreateExternalExpense,
    ) -> Result<ExternalExpenseResult, SplitProviderError> {
        self.wait_to_respond().await;
        let mut state = self.lock();
        if let Some(reason) = state.fail_creates.clone() {
            return Err(SplitProviderError::ApiError(reason));
        }
        state.next_id += 1;
        let external_expense_id = format!("stub-expense-{}", state.next_id);

        state.expenses.push(ExternalExpenseDetail {
            external_expense_id: external_expense_id.clone(),
            description: request.description.clone(),
            cost: request.cost.clone(),
            currency_code: request.currency_code.clone(),
            date: request.date.to_rfc3339(),
            users: request
                .users
                .iter()
                .map(|u| ExternalExpenseUser {
                    external_user_id: u.external_user_id.clone(),
                    first_name: "Stub".to_string(),
                    last_name: "User".to_string(),
                    paid_share: u.paid_share.clone(),
                    owed_share: u.owed_share.clone(),
                })
                .collect(),
            provider_type: self.provider_type,
        });
        state.created.push(request);

        if state.lose_create_responses {
            return Err(SplitProviderError::NetworkError(
                "stub timed out after saving".to_string(),
            ));
        }

        Ok(ExternalExpenseResult {
            external_expense_id,
            external_url: None,
        })
    }

    async fn update_expense(
        &self,
        _credentials: &Value,
        external_expense_id: &str,
        request: UpdateExternalExpense,
    ) -> Result<ExternalExpenseResult, SplitProviderError> {
        let mut state = self.lock();
        state.updated.push(external_expense_id.to_string());
        state.updated_group_ids.push(request.group_id);
        state.updated_removals.push(request.remove_from_group);

        if let Some(expense) = state
            .expenses
            .iter_mut()
            .find(|e| e.external_expense_id == external_expense_id)
        {
            if let Some(description) = request.description {
                expense.description = description;
            }
            if let Some(cost) = request.cost {
                expense.cost = cost;
            }
            if let Some(currency_code) = request.currency_code {
                expense.currency_code = currency_code;
            }
            if let Some(date) = request.date {
                expense.date = date.to_rfc3339();
            }
            if let Some(users) = request.users {
                expense.users = users
                    .iter()
                    .map(|u| ExternalExpenseUser {
                        external_user_id: u.external_user_id.clone(),
                        first_name: "Stub".to_string(),
                        last_name: "User".to_string(),
                        paid_share: u.paid_share.clone(),
                        owed_share: u.owed_share.clone(),
                    })
                    .collect();
            }
        }

        Ok(ExternalExpenseResult {
            external_expense_id: external_expense_id.to_string(),
            external_url: None,
        })
    }

    async fn delete_expense(
        &self,
        _credentials: &Value,
        external_expense_id: &str,
    ) -> Result<(), SplitProviderError> {
        let mut state = self.lock();
        state.deleted.push(external_expense_id.to_string());
        if let Some(reason) = state.fail_deletes.clone() {
            return Err(SplitProviderError::ApiError(reason));
        }
        if let Some(index) = state
            .expenses
            .iter()
            .position(|e| e.external_expense_id == external_expense_id)
        {
            let expense = state.expenses.remove(index);
            state.trashed.push(expense);
        }
        Ok(())
    }

    fn can_undelete(&self) -> bool {
        self.provider_type != SplitProviderType::SplitPro
    }

    async fn get_deleted_expense(
        &self,
        _credentials: &Value,
        external_expense_id: &str,
    ) -> Result<Option<ExternalExpenseDetail>, SplitProviderError> {
        Ok(self
            .lock()
            .trashed
            .iter()
            .find(|e| e.external_expense_id == external_expense_id)
            .cloned())
    }

    /// Splitwise-shaped stubs undelete (same id comes back); SplitPro-shaped stubs
    /// answer `NotSupported`, like the real `SplitProProvider`.
    async fn undelete_expense(
        &self,
        _credentials: &Value,
        external_expense_id: &str,
    ) -> Result<(), SplitProviderError> {
        if !self.can_undelete() {
            return Err(SplitProviderError::NotSupported(
                "stub SplitPro has no undelete".to_string(),
            ));
        }
        let mut state = self.lock();
        state.undeleted.push(external_expense_id.to_string());
        if let Some(reason) = state.fail_undeletes.clone() {
            return Err(SplitProviderError::ApiError(reason));
        }
        let Some(index) = state
            .trashed
            .iter()
            .position(|e| e.external_expense_id == external_expense_id)
        else {
            return Err(SplitProviderError::NotFound(format!(
                "no deleted expense {}",
                external_expense_id
            )));
        };
        let expense = state.trashed.remove(index);
        state.expenses.push(expense);
        Ok(())
    }

    /// Returns the held expenses page by page, optionally narrowed to those involving `friend_id`.
    ///
    /// The date window is ignored on purpose: tests set the dates they want and the
    /// service applies its own cost and candidate filtering on top of this list.
    async fn get_expenses(
        &self,
        _credentials: &Value,
        friend_id: Option<&str>,
        _dated_after: Option<&str>,
        _dated_before: Option<&str>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<ExpensePage, SplitProviderError> {
        let (failure, expenses, offset) = {
            let mut state = self.lock();
            state.searched_offsets.push(offset.unwrap_or(0));
            let offset = offset.filter(|_| !state.ignore_offsets);
            (state.fail_searches.clone(), state.expenses.clone(), offset)
        };
        self.wait_to_respond().await;
        if let Some(reason) = failure {
            return Err(SplitProviderError::ApiError(reason));
        }

        let expenses = match friend_id {
            Some(friend) => expenses
                .into_iter()
                .filter(|e| e.users.iter().any(|u| u.external_user_id == friend))
                .collect(),
            None => expenses,
        };
        Ok(ExpensePage::cut_from(expenses, limit, offset))
    }

    async fn get_expense_by_id(
        &self,
        _credentials: &Value,
        external_expense_id: &str,
    ) -> Result<Option<ExternalExpenseDetail>, SplitProviderError> {
        Ok(self
            .lock()
            .expenses
            .iter()
            .find(|e| e.external_expense_id == external_expense_id)
            .cloned())
    }

    /// Returns the seeded groups, or `NotSupported` when nothing enabled them.
    ///
    /// Defaulting to `NotSupported` keeps the unseeded stub honest: a provider that
    /// cannot list groups must not look like one that has none, or a test would prove
    /// validation passes when it was actually skipped.
    async fn get_groups(
        &self,
        _credentials: &Value,
    ) -> Result<Vec<ExternalGroup>, SplitProviderError> {
        let mut state = self.lock();
        state.get_groups_calls += 1;
        if !state.groups_supported {
            return Err(SplitProviderError::NotSupported(
                "stub provider has no groups seeded".to_string(),
            ));
        }
        Ok(state.groups.clone())
    }

    async fn get_friend_balances(
        &self,
        _credentials: &Value,
        friend_ids: &[String],
    ) -> Result<HashMap<String, Vec<CurrencyAmount>>, SplitProviderError> {
        let state = self.lock();
        if let Some(reason) = state.fail_balances.clone() {
            return Err(SplitProviderError::ApiError(reason));
        }
        Ok(friend_ids
            .iter()
            .filter_map(|id| Some((id.clone(), state.balances.get(id)?.clone())))
            .collect())
    }

    async fn get_shared_expenses(
        &self,
        credentials: &Value,
        friend_id: &str,
    ) -> Result<Vec<SharedExpense>, SplitProviderError> {
        self.get_expenses(credentials, Some(friend_id), None, None, None, None)
            .await?
            .expenses
            .iter()
            .map(|expense| Self::shared(expense, friend_id))
            .collect()
    }

    async fn get_shared_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
        friend_id: &str,
    ) -> Result<Option<SharedExpense>, SplitProviderError> {
        self.get_expense_by_id(credentials, external_expense_id)
            .await?
            .map(|expense| Self::shared(&expense, friend_id))
            .transpose()
    }

    /// Fails and loses its answer with the same switches as `create_expense`.
    async fn create_group(
        &self,
        _credentials: &Value,
        request: CreateExternalGroup,
    ) -> Result<ExternalGroup, SplitProviderError> {
        self.wait_to_respond().await;
        let mut state = self.lock();
        if let Some(reason) = state.fail_creates.clone() {
            return Err(SplitProviderError::ApiError(reason));
        }
        let owner = ExternalGroupMember {
            external_user_id: STUB_USER_ID.to_string(),
            first_name: "Group".to_string(),
            last_name: "Payer".to_string(),
        };
        let group = ExternalGroup {
            external_group_id: (7_000_001 + state.created_groups.len()).to_string(),
            name: request.name.clone(),
            members: [vec![owner], request.members.clone()].concat(),
        };
        state.groups.push(group.clone());
        state.created_groups.push(request);
        if state.lose_create_responses {
            return Err(SplitProviderError::NetworkError(
                "stub timed out after saving".to_string(),
            ));
        }
        Ok(group)
    }

    async fn validate_credentials(&self, _credentials: &Value) -> Result<bool, SplitProviderError> {
        Ok(true)
    }

    async fn refresh_credentials(
        &self,
        _credentials: &Value,
    ) -> Result<Option<Value>, SplitProviderError> {
        Ok(None)
    }
}
