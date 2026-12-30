//! Lets a confirmed request send the writes that were confirmed, and no others.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use serde_json::Value;

use super::{
    UNPREVIEWED, create_group_token, create_token, delete_token, undelete_token, update_token,
};
use crate::services::split_provider::{
    CreateExternalExpense, CreateExternalGroup, CurrencyAmount, ExpensePage, ExternalExpenseDetail,
    ExternalExpenseResult, ExternalGroup, SharedExpense, SplitProvider, SplitProviderError,
    UpdateExternalExpense,
};
use crate::types::SplitProviderType;

/// The tokens a user confirmed. Each allows one write; clones share what is left.
#[derive(Clone)]
pub struct ConfirmedWrites {
    tokens: Arc<[String]>,
    left: Arc<Mutex<Vec<String>>>,
}

impl ConfirmedWrites {
    pub fn new(tokens: Vec<String>) -> Self {
        Self {
            left: Arc::new(Mutex::new(tokens.clone())),
            tokens: tokens.into(),
        }
    }

    /// Nothing may be written: the rehearsal found nothing to confirm.
    pub fn none() -> Self {
        Self::new(Vec::new())
    }

    pub fn tokens(&self) -> Vec<String> {
        self.tokens.to_vec()
    }

    fn take(&self, token: &str) -> Result<(), SplitProviderError> {
        let mut left = self.left.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = left.iter().position(|t| t == token) {
            left.swap_remove(index);
            return Ok(());
        }
        if left.iter().any(|t| t == UNPREVIEWED) {
            return Ok(());
        }
        Err(SplitProviderError::NotConfirmed)
    }
}

/// A split provider that checks every write against the confirmed ones before sending it.
pub struct GuardedProvider {
    inner: Arc<dyn SplitProvider>,
    confirmed: ConfirmedWrites,
    /// Expenses created through this guard. The rehearsal could not know their ids.
    created: Mutex<HashSet<String>>,
}

impl GuardedProvider {
    pub fn wrap(
        inner: Arc<dyn SplitProvider>,
        confirmed: ConfirmedWrites,
    ) -> Arc<dyn SplitProvider> {
        Arc::new(Self {
            inner,
            confirmed,
            created: Mutex::new(HashSet::new()),
        })
    }

    fn created(&self) -> MutexGuard<'_, HashSet<String>> {
        self.created.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn known_id<'a>(&self, expense_id: &'a str) -> &'a str {
        if self.created().contains(expense_id) {
            super::recorder::NEW_EXPENSE
        } else {
            expense_id
        }
    }
}

#[async_trait]
impl SplitProvider for GuardedProvider {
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
        self.confirmed
            .take(&create_token(self.provider_type(), &request))?;
        let created = self.inner.create_expense(credentials, request).await?;
        self.created().insert(created.external_expense_id.clone());
        Ok(created)
    }

    async fn update_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
        request: UpdateExternalExpense,
    ) -> Result<ExternalExpenseResult, SplitProviderError> {
        self.confirmed.take(&update_token(
            self.provider_type(),
            self.known_id(external_expense_id),
            &request,
        ))?;
        self.inner
            .update_expense(credentials, external_expense_id, request)
            .await
    }

    async fn delete_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<(), SplitProviderError> {
        self.confirmed.take(&delete_token(
            self.provider_type(),
            self.known_id(external_expense_id),
        ))?;
        self.inner
            .delete_expense(credentials, external_expense_id)
            .await
    }

    async fn undelete_expense(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<(), SplitProviderError> {
        // Answers `NotSupported` without sending anything, which is not a write.
        if self.can_undelete() {
            self.confirmed.take(&undelete_token(
                self.provider_type(),
                self.known_id(external_expense_id),
            ))?;
        }
        self.inner
            .undelete_expense(credentials, external_expense_id)
            .await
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
        self.inner
            .get_expenses(
                credentials,
                friend_id,
                dated_after,
                dated_before,
                limit,
                offset,
            )
            .await
    }

    async fn get_expense_by_id(
        &self,
        credentials: &Value,
        external_expense_id: &str,
    ) -> Result<Option<ExternalExpenseDetail>, SplitProviderError> {
        self.inner
            .get_expense_by_id(credentials, external_expense_id)
            .await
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
        self.inner.get_groups(credentials).await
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
        credentials: &Value,
        request: CreateExternalGroup,
    ) -> Result<ExternalGroup, SplitProviderError> {
        self.confirmed
            .take(&create_group_token(self.provider_type(), &request))?;
        self.inner.create_group(credentials, request).await
    }

    async fn validate_credentials(&self, credentials: &Value) -> Result<bool, SplitProviderError> {
        self.inner.validate_credentials(credentials).await
    }

    async fn refresh_credentials(
        &self,
        credentials: &Value,
    ) -> Result<Option<Value>, SplitProviderError> {
        self.inner.refresh_credentials(credentials).await
    }
}
