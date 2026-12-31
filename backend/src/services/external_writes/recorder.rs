//! A split provider for rehearsals: reads go to the real one, writes are only recorded.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::Value;
use uuid::Uuid;

use super::{
    ExternalWrite, WriteAction, create_group_token, create_token, delete_token, provider_name,
    undelete_token, update_token,
};
use crate::services::split_provider::{
    CreateExternalExpense, CreateExternalGroup, CurrencyAmount, ExpensePage, ExpenseUser,
    ExternalExpenseDetail, ExternalExpenseResult, ExternalExpenseUser, ExternalGroup,
    SharedExpense, SplitProvider, SplitProviderError, UpdateExternalExpense,
};
use crate::services::split_sync_service::extract_external_user_id;
use crate::types::SplitProviderType;

/// Stands for the id of an expense created in the same request.
pub(super) const NEW_EXPENSE: &str = "new";
const REHEARSED_ID_PREFIX: &str = "rehearsal-";

/// Time one request may spend reading how its expenses look now. A bulk delete of hundreds
/// still lists every delete after that, without the shares.
const READ_BUDGET: Duration = Duration::from_secs(6);

/// Where the expense ends up on the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GroupMove {
    /// Left as the provider has it.
    None,
    Into(i64),
    Out,
}

/// How the expense looked before the write.
#[derive(Debug, Clone)]
pub(super) enum Before {
    /// It does not exist yet, or was deleted.
    Absent,
    Expense(ExternalExpenseDetail),
    /// Reading it failed or was skipped.
    Unknown,
}

/// One provider call the request would make.
#[derive(Debug, Clone)]
pub(super) struct RecordedWrite {
    pub action: WriteAction,
    pub provider: SplitProviderType,
    /// The provider's id, or a made-up one for an expense this request creates.
    pub expense_id: String,
    pub before: Before,
    pub after: Option<ExternalExpenseDetail>,
    pub group: GroupMove,
    /// The user's own id on the provider.
    pub own_id: Option<String>,
    pub token: String,
}

impl RecordedWrite {
    /// The expense was created by this same request, so nobody else has seen its id.
    pub fn is_new(&self) -> bool {
        self.expense_id.starts_with(REHEARSED_ID_PREFIX)
    }
}

#[derive(Default)]
struct Log {
    writes: Vec<RecordedWrite>,
    /// Writes that are not about an expense: groups, and services other than split providers.
    other: Vec<ExternalWrite>,
    /// Tokens of the groups in `other`.
    group_tokens: Vec<String>,
    /// Expenses as the recorded writes leave them (`None` = deleted), so later reads in the
    /// same request see them that way.
    expenses: HashMap<(SplitProviderType, String), Option<ExternalExpenseDetail>>,
    groups: HashMap<SplitProviderType, Vec<ExternalGroup>>,
    /// Expenses the request itself says to create, from a choice the user made.
    chosen: HashSet<String>,
    read_time: Duration,
}

/// Everything one rehearsal recorded.
#[derive(Default)]
pub struct WriteLog(Mutex<Log>);

impl WriteLog {
    fn lock(&self) -> MutexGuard<'_, Log> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Record a write to a service that is not a split provider.
    pub fn record(&self, write: ExternalWrite) {
        self.lock().other.push(write);
    }

    /// The user picked this new expense from the preview, so it needs no second question.
    pub fn was_chosen(&self, expense_id: &str) {
        self.lock().chosen.insert(expense_id.to_string());
    }

    pub(super) fn is_chosen(&self, write: &RecordedWrite) -> bool {
        write.action == WriteAction::Create && self.lock().chosen.contains(&write.expense_id)
    }

    pub(super) fn writes(&self) -> Vec<RecordedWrite> {
        self.lock().writes.clone()
    }

    pub(super) fn other_writes(&self) -> Vec<ExternalWrite> {
        self.lock().other.clone()
    }

    pub(super) fn group_tokens(&self) -> Vec<String> {
        self.lock().group_tokens.clone()
    }

    pub(super) fn group_name(&self, provider: SplitProviderType, group_id: &str) -> Option<String> {
        self.lock()
            .groups
            .get(&provider)?
            .iter()
            .find(|g| g.external_group_id == group_id)
            .map(|g| g.name.clone())
    }
}

pub struct RecordingProvider {
    inner: Arc<dyn SplitProvider>,
    log: Arc<WriteLog>,
}

impl RecordingProvider {
    pub fn wrap(inner: Arc<dyn SplitProvider>, log: Arc<WriteLog>) -> Arc<dyn SplitProvider> {
        Arc::new(Self { inner, log })
    }

    fn key(&self, expense_id: &str) -> (SplitProviderType, String) {
        (self.provider_type(), expense_id.to_string())
    }

    /// The expense as the user would see it on the provider right now.
    async fn before(&self, credentials: &Value, expense_id: &str, deleted: bool) -> Before {
        if !deleted {
            let recorded = self.log.lock().expenses.get(&self.key(expense_id)).cloned();
            match recorded {
                Some(Some(expense)) => return Before::Expense(expense),
                Some(None) => return Before::Absent,
                None => {}
            }
        }
        if self.log.lock().read_time > READ_BUDGET {
            return Before::Unknown;
        }
        let started = Instant::now();
        let read = if deleted {
            self.inner
                .get_deleted_expense(credentials, expense_id)
                .await
        } else {
            self.inner.get_expense_by_id(credentials, expense_id).await
        };
        self.log.lock().read_time += started.elapsed();
        match read {
            Ok(Some(expense)) => Before::Expense(expense),
            Ok(None) => Before::Absent,
            Err(e) => {
                tracing::warn!("Rehearsal could not read expense {}: {}", expense_id, e);
                Before::Unknown
            }
        }
    }

    fn push(&self, write: RecordedWrite) {
        let mut log = self.log.lock();
        log.expenses.insert(
            (write.provider, write.expense_id.clone()),
            write.after.clone(),
        );
        log.writes.push(write);
    }

    fn token_id<'a>(&self, expense_id: &'a str) -> &'a str {
        if expense_id.starts_with(REHEARSED_ID_PREFIX) {
            NEW_EXPENSE
        } else {
            expense_id
        }
    }
}

fn detail_users(users: &[ExpenseUser]) -> Vec<ExternalExpenseUser> {
    users
        .iter()
        .map(|u| ExternalExpenseUser {
            external_user_id: u.external_user_id.clone(),
            first_name: String::new(),
            last_name: String::new(),
            paid_share: u.paid_share.clone(),
            owed_share: u.owed_share.clone(),
        })
        .collect()
}

#[async_trait]
impl SplitProvider for RecordingProvider {
    fn provider_type(&self) -> SplitProviderType {
        self.inner.provider_type()
    }

    fn check_supported(&self, request: &CreateExternalExpense) -> Result<(), SplitProviderError> {
        self.inner.check_supported(request)
    }

    fn can_undelete(&self) -> bool {
        self.inner.can_undelete()
    }

    async fn create_expense(
        &self,
        credentials: &Value,
        request: CreateExternalExpense,
    ) -> Result<ExternalExpenseResult, SplitProviderError> {
        self.inner.check_supported(&request)?;
        let provider = self.provider_type();
        let token = create_token(provider, &request);
        let expense_id = format!("{}{}", REHEARSED_ID_PREFIX, Uuid::new_v4());
        self.push(RecordedWrite {
            action: WriteAction::Create,
            provider,
            expense_id: expense_id.clone(),
            before: Before::Absent,
            after: Some(ExternalExpenseDetail {
                external_expense_id: expense_id.clone(),
                description: request.description,
                cost: request.cost,
                currency_code: request.currency_code,
                date: request.date.to_rfc3339(),
                users: detail_users(&request.users),
                provider_type: provider,
            }),
            group: request.group_id.map_or(GroupMove::None, GroupMove::Into),
            own_id: extract_external_user_id(credentials),
            token,
        });
        Ok(ExternalExpenseResult {
            external_expense_id: expense_id,
            external_url: None,
        })
    }

    async fn update_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
        request: UpdateExternalExpense,
    ) -> Result<ExternalExpenseResult, SplitProviderError> {
        let provider = self.provider_type();
        let token = update_token(provider, self.token_id(external_expense_id), &request);
        let before = self.before(credentials, external_expense_id, false).await;
        let old = match &before {
            Before::Expense(expense) => Some(expense),
            _ => None,
        };
        let group = match (request.group_id, request.remove_from_group) {
            (Some(id), _) => GroupMove::Into(id),
            (None, true) => GroupMove::Out,
            (None, false) => GroupMove::None,
        };
        let users = request
            .users
            .as_deref()
            .map(detail_users)
            .or_else(|| old.map(|e| e.users.clone()))
            .unwrap_or_default();
        let after = ExternalExpenseDetail {
            external_expense_id: external_expense_id.to_string(),
            description: request
                .description
                .or_else(|| old.map(|e| e.description.clone()))
                .unwrap_or_default(),
            cost: request
                .cost
                .or_else(|| old.map(|e| e.cost.clone()))
                .unwrap_or_default(),
            currency_code: request
                .currency_code
                .or_else(|| old.map(|e| e.currency_code.clone()))
                .unwrap_or_default(),
            date: request
                .date
                .map(|d| d.to_rfc3339())
                .or_else(|| old.map(|e| e.date.clone()))
                .unwrap_or_default(),
            users,
            provider_type: provider,
        };
        // The check a create gets. Built from the parts that decide it.
        self.inner.check_supported(&CreateExternalExpense {
            description: after.description.clone(),
            cost: after.cost.clone(),
            currency_code: after.currency_code.clone(),
            date: chrono::Utc::now(),
            group_id: request.group_id,
            users: request.users.clone().unwrap_or_default(),
            notes: None,
        })?;
        // Moving "out" needs the group's name, which no other read asks for.
        if group != GroupMove::None {
            let _ = self.get_groups(credentials).await;
        }
        self.push(RecordedWrite {
            action: WriteAction::Update,
            provider,
            expense_id: external_expense_id.to_string(),
            before,
            after: Some(after),
            group,
            own_id: extract_external_user_id(credentials),
            token,
        });
        Ok(ExternalExpenseResult {
            external_expense_id: external_expense_id.to_string(),
            external_url: None,
        })
    }

    async fn delete_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<(), SplitProviderError> {
        let provider = self.provider_type();
        let before = self.before(credentials, external_expense_id, false).await;
        self.push(RecordedWrite {
            action: WriteAction::Delete,
            provider,
            expense_id: external_expense_id.to_string(),
            before,
            after: None,
            group: GroupMove::None,
            own_id: extract_external_user_id(credentials),
            token: delete_token(provider, self.token_id(external_expense_id)),
        });
        Ok(())
    }

    async fn undelete_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<(), SplitProviderError> {
        if !self.inner.can_undelete() {
            return Err(SplitProviderError::NotSupported(
                "this provider cannot bring back a deleted expense".to_string(),
            ));
        }
        let provider = self.provider_type();
        let after = match self.before(credentials, external_expense_id, true).await {
            Before::Expense(expense) => Some(expense),
            _ => None,
        };
        self.push(RecordedWrite {
            action: WriteAction::Restore,
            provider,
            expense_id: external_expense_id.to_string(),
            before: Before::Absent,
            after,
            group: GroupMove::None,
            own_id: extract_external_user_id(credentials),
            token: undelete_token(provider, self.token_id(external_expense_id)),
        });
        Ok(())
    }

    async fn get_expenses(
        &self,
        credentials: &Value,
        friend_id: Option<&str>,
        dated_after: Option<&str>,
        dated_before: Option<&str>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<ExpensePage, SplitProviderError> {
        let mut page = self
            .inner
            .get_expenses(
                credentials,
                friend_id,
                dated_after,
                dated_before,
                limit,
                offset,
            )
            .await?;
        let log = self.log.lock();
        page.expenses = page
            .expenses
            .into_iter()
            .filter_map(
                |expense| match log.expenses.get(&self.key(&expense.external_expense_id)) {
                    Some(changed) => changed.clone(),
                    None => Some(expense),
                },
            )
            .collect();
        Ok(page)
    }

    async fn get_expense_by_id(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<Option<ExternalExpenseDetail>, SplitProviderError> {
        let recorded = self
            .log
            .lock()
            .expenses
            .get(&self.key(external_expense_id))
            .cloned();
        match recorded {
            Some(expense) => Ok(expense),
            None => {
                self.inner
                    .get_expense_by_id(credentials, external_expense_id)
                    .await
            }
        }
    }

    async fn get_deleted_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<Option<ExternalExpenseDetail>, SplitProviderError> {
        self.inner
            .get_deleted_expense(credentials, external_expense_id)
            .await
    }

    async fn get_groups(
        &self,
        credentials: &Value,
    ) -> Result<Vec<ExternalGroup>, SplitProviderError> {
        let cached = self.log.lock().groups.get(&self.provider_type()).cloned();
        if let Some(groups) = cached {
            return Ok(groups);
        }
        let groups = self.inner.get_groups(credentials).await?;
        self.log
            .lock()
            .groups
            .insert(self.provider_type(), groups.clone());
        Ok(groups)
    }

    async fn get_friend_balances(
        &self,
        credentials: &Value,
        friend_ids: &[String],
    ) -> Result<HashMap<String, Vec<CurrencyAmount>>, SplitProviderError> {
        self.inner
            .get_friend_balances(credentials, friend_ids)
            .await
    }

    async fn get_shared_expenses(
        &self,
        credentials: &Value,
        friend_id: &str,
    ) -> Result<Vec<SharedExpense>, SplitProviderError> {
        self.inner.get_shared_expenses(credentials, friend_id).await
    }

    async fn get_shared_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
        friend_id: &str,
    ) -> Result<Option<SharedExpense>, SplitProviderError> {
        self.inner
            .get_shared_expense(credentials, external_expense_id, friend_id)
            .await
    }

    async fn create_group(
        &self,
        _credentials: &Value,
        request: CreateExternalGroup,
    ) -> Result<ExternalGroup, SplitProviderError> {
        let provider = self.provider_type();
        let names: Vec<String> = request.members.iter().map(|m| m.display_name()).collect();
        let mut log = self.log.lock();
        log.group_tokens
            .push(create_group_token(provider, &request));
        log.other.push(ExternalWrite {
            action: WriteAction::CreateGroup,
            summary: format!(
                "Create the group “{}” on {}",
                request.name,
                provider_name(provider)
            ),
            transaction_id: None,
            expense_url: None,
            currency: None,
            currency_before: None,
            changes: Vec::new(),
            people: Vec::new(),
            note: Some(format!("Its members will see it: {}.", names.join(", "))),
        });
        Ok(ExternalGroup {
            external_group_id: format!("{}{}", REHEARSED_ID_PREFIX, Uuid::new_v4()),
            name: request.name,
            members: request.members,
        })
    }

    async fn validate_credentials(&self, credentials: &Value) -> Result<bool, SplitProviderError> {
        self.inner.validate_credentials(credentials).await
    }

    async fn refresh_credentials(
        &self,
        _credentials: &Value,
    ) -> Result<Option<Value>, SplitProviderError> {
        // A refresh can replace the token on the provider's side, and the new one would be
        // rolled back with the rest.
        Ok(None)
    }
}
