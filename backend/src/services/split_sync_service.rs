use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex};

use bigdecimal::BigDecimal;
use chrono::Utc;
use diesel::prelude::*;
use uuid::Uuid;

use crate::DbPool;
use crate::errors::{ApiError, ApiResult};
use crate::models::account::Account;
use crate::models::debt_transaction_metadata::{
    ExpenseParticipantInput, NewDebtTransactionMetadata,
};
use crate::models::person::NewPerson;
use crate::models::person_split_config::{NewPersonSplitConfig, PersonSplitConfig};
use crate::models::split_group_config::NewSplitGroupConfig;
use crate::models::split_link::{SplitLinkAction, SplitLinkReview};
use crate::models::split_provider::SplitProvider as SplitProviderModel;
use crate::models::split_sync_record::{
    NewSplitSyncRecord, SplitSyncRecord, SyncStatus, UpdateSplitSyncRecord,
};
use crate::models::transaction::{NewTransaction, Transaction};
use crate::models::transaction_split::{NewTransactionSplit, TransactionSplit};
use crate::repositories;
use crate::repositories::split_sync_record::{CreateOutcome, SplitSyncRecordRepository};
use crate::schema::{
    accounts, person_split_configs, split_providers, transaction_splits, transactions,
};
use crate::services::drift_ignore_service;
use crate::services::external_writes::{WriteLog, provider_name};
use crate::services::http_clients::ProviderClients;
use crate::services::preferences_service;
use crate::services::split_comparison::{DebtDetails, LocalExpense, is_repayment};
use crate::services::split_matching::RecentSearches;
use crate::services::split_provider::{
    CreateExternalExpense, CreateExternalGroup, ExpenseUser, ExternalExpenseDetail, ExternalGroup,
    ExternalGroupMember, SplitProvider, SplitProviderError, UpdateExternalExpense, all_providers,
};
use crate::services::split_sync_lock::SplitSyncLocks;
use crate::services::transaction_rules as rules;
use crate::types::{AccountType, CurrencyCode, SplitProviderType};
use crate::utils::encryption;

/// `status` of a sync that has to ask the user first
pub(crate) const NEEDS_REVIEW: &str = "needs_review";

/// Maximum number of retry attempts for failed syncs
const MAX_RETRY_COUNT: i32 = 5;

/// How many expenses a search asks for at a time
const SEARCH_PAGE_SIZE: u32 = 200;

/// One provider's share of a transaction's splits: the provider id and the rows whose
/// people map to it.
type ProviderBucket = (Uuid, Vec<(TransactionSplit, PersonSplitConfig)>);

/// Provider group listings cached for one sync run, keyed by provider row id.
type GroupsCache = Arc<Mutex<HashMap<Uuid, Vec<ExternalGroup>>>>;

/// Service for syncing transaction splits to external split providers
#[derive(Clone)]
pub struct SplitSyncService {
    pool: DbPool,
    providers: Arc<HashMap<SplitProviderType, Arc<dyn SplitProvider>>>,
    /// Provider groups already read during this sync run, keyed by provider row id.
    ///
    /// `None` outside a run: a single push always reads the groups fresh. A bulk sync
    /// calls [`Self::for_sync_run`] so N grouped pushes share ONE `get_groups` call
    /// instead of making N heavy calls against a rate-limited API (#113).
    groups_cache: Option<GroupsCache>,
    /// Keeps syncs of one transaction from overlapping (#198).
    locks: SplitSyncLocks,
    /// What the match preview read from the providers a moment ago (#365).
    recent_searches: RecentSearches,
    /// Set when this is a rehearsal: where its writes are listed.
    rehearsal: Option<Arc<WriteLog>>,
}

impl SplitSyncService {
    /// Create a new SplitSyncService with all available providers, on its own HTTP clients
    pub fn new(pool: DbPool) -> Self {
        Self::with_providers(pool, all_providers(&ProviderClients::build()))
    }

    /// The implementation for a provider type, if it is registered.
    pub fn provider(&self, provider_type: SplitProviderType) -> Option<&Arc<dyn SplitProvider>> {
        self.providers.get(&provider_type)
    }

    /// A copy of this service for one sync run, with its own empty provider-groups cache.
    ///
    /// Group listings read during the run are reused for the rest of it, then dropped
    /// with the copy, so a later run (or a single push) sees provider-side changes.
    pub fn for_sync_run(&self) -> Self {
        Self {
            pool: self.pool.clone(),
            providers: self.providers.clone(),
            groups_cache: Some(Arc::new(Mutex::new(HashMap::new()))),
            locks: self.locks.clone(),
            recent_searches: self.recent_searches.clone(),
            rehearsal: self.rehearsal.clone(),
        }
    }

    /// This service with every provider replaced by what `wrap` makes of it. It shares the
    /// database and the locks.
    pub fn with_wrapped_providers(
        &self,
        wrap: impl Fn(Arc<dyn SplitProvider>) -> Arc<dyn SplitProvider>,
    ) -> Self {
        let providers = self
            .providers
            .iter()
            .map(|(provider_type, provider)| (*provider_type, wrap(provider.clone())))
            .collect();
        Self {
            pool: self.pool.clone(),
            providers: Arc::new(providers),
            groups_cache: None,
            locks: self.locks.clone(),
            recent_searches: self.recent_searches.clone(),
            rehearsal: self.rehearsal.clone(),
        }
    }

    /// Like [`Self::with_wrapped_providers`], on a rehearsal's own database connection.
    pub fn for_rehearsal(
        &self,
        pool: DbPool,
        log: Arc<WriteLog>,
        wrap: impl Fn(Arc<dyn SplitProvider>) -> Arc<dyn SplitProvider>,
    ) -> Self {
        Self {
            pool,
            rehearsal: Some(log),
            locks: SplitSyncLocks::none(),
            ..self.with_wrapped_providers(wrap)
        }
    }

    /// Run `work` while no other sync of this transaction runs, in this process or in
    /// the worker (#198).
    ///
    /// Every public entry point that can end in `create_expense` goes through here, and
    /// so does every one that deletes the transaction's expenses: a delete that ran
    /// beside a create would not see that expense and would leave it behind (#220).
    /// `work` must read the transaction and its sync records itself: what the caller
    /// read before waiting may be out of date. `work` must not call another entry point
    /// that takes the lock, or it would wait for itself.
    ///
    /// It runs on its own task because a dropped request must not release the lock
    /// while its create is still on the way to the provider: the next sync would not
    /// find that expense yet and would create a second one.
    async fn with_transaction_lock<T, F, Fut>(&self, transaction_id: Uuid, work: F) -> ApiResult<T>
    where
        T: Send + 'static,
        F: FnOnce(Self) -> Fut + Send + 'static,
        Fut: Future<Output = ApiResult<T>> + Send + 'static,
    {
        let service = self.clone();
        tokio::spawn(async move {
            let _lock = service.locks.acquire(transaction_id).await?;
            work(service.clone()).await
        })
        .await
        .map_err(|e| {
            tracing::error!(
                "Split sync task for transaction {} failed: {}",
                transaction_id,
                e
            );
            ApiError::Internal
        })?
    }

    /// The provider's groups: from this run's cache when there is one, else fetched.
    /// Only successful listings are cached, so a failure is retried by the next push.
    async fn provider_groups(
        &self,
        provider_id: Uuid,
        provider: &Arc<dyn SplitProvider>,
        credentials: &serde_json::Value,
    ) -> Result<Vec<ExternalGroup>, SplitProviderError> {
        if let Some(cache) = &self.groups_cache {
            let cached = cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&provider_id)
                .cloned();
            if let Some(groups) = cached {
                return Ok(groups);
            }
        }
        let groups = provider.get_groups(credentials).await?;
        if let Some(cache) = &self.groups_cache {
            cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(provider_id, groups.clone());
        }
        Ok(groups)
    }

    /// Create a SplitSyncService with an explicit provider registry.
    ///
    /// Production code must pass the canonical registry, [`all_providers`]. Integration
    /// tests pass a [`StubSplitProvider`](crate::services::split_provider::StubSplitProvider)
    /// instead of making real HTTP calls.
    pub fn with_providers(
        pool: DbPool,
        providers: HashMap<SplitProviderType, Arc<dyn SplitProvider>>,
    ) -> Self {
        Self {
            locks: SplitSyncLocks::new(pool.clone()),
            pool,
            providers: Arc::new(providers),
            groups_cache: None,
            recent_searches: RecentSearches::default(),
            rehearsal: None,
        }
    }

    pub(crate) fn recent_searches(&self) -> &RecentSearches {
        &self.recent_searches
    }

    /// Sync when ONE split is removed from a transaction that stays alive.
    ///
    /// Not for whole-transaction deletes: the split rows of a soft-deleted transaction
    /// are untouched, so this function would see every split as still present, take
    /// the update branch and never delete the expense (#118). Soft delete and restore
    /// go through [`Self::on_transaction_soft_deleted`] and
    /// [`Self::on_transaction_restored`] instead.
    ///
    /// If no splits remain for a provider, delete the expense
    /// Otherwise, update the expense with remaining users
    pub async fn on_split_deleted(
        &self,
        transaction_id: Uuid,
        deleted_split_id: Uuid,
    ) -> ApiResult<()> {
        // Fetch remaining splits for this transaction
        let (transaction, splits_with_configs) =
            self.fetch_transaction_and_splits(transaction_id).await?;

        // A soft-deleted transaction keeps every split row, so the branch below would
        // see all of them as "remaining", update the expense instead of deleting it,
        // and then throw the record away (#118). The whole transaction is gone, so
        // mirror that instead: delete the expense once and keep the records.
        if transaction.is_deleted {
            return self.on_transaction_soft_deleted(transaction_id).await;
        }

        // Get sync records for the deleted split
        let deleted_sync_records =
            SplitSyncRecordRepository::find_by_split_id(&self.pool, deleted_split_id)?;

        // Group remaining splits by provider
        let grouped = self.group_splits_by_provider(splits_with_configs);

        // For each provider that had the deleted split
        for deleted_record in deleted_sync_records {
            let provider_id = deleted_record.split_provider_id;

            // Check if there are remaining splits for this provider
            if let Some(remaining_splits) = grouped.get(&provider_id) {
                // Update expense with remaining users
                if let Err(e) = self
                    .update_splits_group(&transaction, provider_id, remaining_splits.clone())
                    .await
                {
                    tracing::error!(
                        "Failed to update expense after split deletion for provider {}: {}",
                        provider_id,
                        e
                    );
                }
            } else {
                // No remaining splits for this provider, delete the expense
                if let Some(external_expense_id) = deleted_record.external_expense_id {
                    if let Err(e) = self.delete_expense(provider_id, &external_expense_id).await {
                        tracing::error!(
                            "Failed to delete expense {} from provider {}: {}",
                            external_expense_id,
                            provider_id,
                            e
                        );
                    }
                }
            }

            // Delete the sync record for the deleted split
            if let Err(e) = SplitSyncRecordRepository::delete(&self.pool, deleted_record.id) {
                tracing::error!("Failed to delete sync record {}: {}", deleted_record.id, e);
            }
        }

        Ok(())
    }

    /// Mirror a whole-transaction soft delete onto the split provider (#118).
    ///
    /// Call this AFTER the soft delete has committed. Every remote expense the
    /// transaction's records point at is deleted, once per expense (not once per
    /// split), and the records are KEPT, marked `deleted`, with their
    /// `external_expense_id` intact: restore needs that id to undelete or re-point
    /// (#115). Records are only removed when the transaction is permanently deleted.
    ///
    /// A failed provider call marks that expense's records `failed` with the reason,
    /// so the divergence is visible and retryable, and is returned as an error.
    /// Does nothing if the transaction is not (or no longer) in the trash.
    ///
    /// An expense whose create got no answer is looked for first (#240), see
    /// [`Self::trace_unconfirmed_creates`].
    ///
    /// Waits for a sync of this transaction that is still running, so the expense that
    /// sync creates is recorded by then and is deleted too (#220).
    pub async fn on_transaction_soft_deleted(&self, transaction_id: Uuid) -> ApiResult<()> {
        self.with_transaction_lock(transaction_id, move |service| async move {
            service.delete_trashed_expenses(transaction_id).await
        })
        .await
    }

    /// The work of [`Self::on_transaction_soft_deleted`], for callers that already hold
    /// the transaction's lock.
    async fn delete_trashed_expenses(&self, transaction_id: Uuid) -> ApiResult<()> {
        let transaction = self.find_transaction(transaction_id)?;
        if !transaction.is_deleted {
            return Ok(());
        }

        // First, so an expense it finds is deleted below like any other.
        let mut failures = self.trace_unconfirmed_creates(transaction_id).await?;

        let records =
            SplitSyncRecordRepository::find_by_transaction_id(&self.pool, transaction_id)?;
        let targets = records_by_expense(&records, |r| r.status() != SyncStatus::Deleted);

        for ((provider_id, expense_id), record_ids) in targets {
            match self.delete_remote_expense(provider_id, &expense_id).await {
                Ok(()) => {
                    SplitSyncRecordRepository::set_status_for_ids(
                        &self.pool,
                        &record_ids,
                        SyncStatus::Deleted,
                        None,
                    )?;
                }
                Err(reason) => {
                    let message =
                        format!("Deleting the expense on the provider failed: {}", reason);
                    SplitSyncRecordRepository::set_status_for_ids(
                        &self.pool,
                        &record_ids,
                        SyncStatus::Failed,
                        Some(message.clone()),
                    )?;
                    failures.push(format!("expense {}: {}", expense_id, message));
                }
            }
        }

        if failures.is_empty() {
            Ok(())
        } else {
            Err(ApiError::External(failures.join("; ")))
        }
    }

    /// Settle the records of a trashed transaction whose create got no answer (#240): the
    /// provider may hold an expense no record names.
    ///
    /// - Found: the records are pointed at it, so the caller deletes it and a restore can
    ///   bring it back.
    /// - Nothing like it there: the records are marked `deleted`.
    /// - Something similar: it may have been added by hand, and other people see it, so it
    ///   is never deleted on a guess. The records say what was found. This is not a
    ///   failure, or an expense the user wants to keep would hold the transaction in the
    ///   trash for good.
    ///
    /// Returns the providers that could not be searched. Their delete is still owed.
    async fn trace_unconfirmed_creates(&self, transaction_id: Uuid) -> ApiResult<Vec<String>> {
        let mut unconfirmed: BTreeMap<Uuid, Vec<SplitSyncRecord>> = BTreeMap::new();
        for record in SplitSyncRecordRepository::find_by_transaction_id(&self.pool, transaction_id)?
        {
            if record.create_unconfirmed
                && record.external_expense_id.is_none()
                && record.status() != SyncStatus::Deleted
            {
                unconfirmed
                    .entry(record.split_provider_id)
                    .or_default()
                    .push(record);
            }
        }
        if unconfirmed.is_empty() {
            return Ok(Vec::new());
        }

        let (transaction, splits_with_configs) =
            self.fetch_transaction_and_splits(transaction_id).await?;
        let mut grouped = self.group_splits_by_provider(splits_with_configs);

        let mut failures = Vec::new();
        for (provider_id, records) in unconfirmed {
            let record_ids: Vec<Uuid> = records.iter().map(|r| r.id).collect();
            let splits = grouped.remove(&provider_id).unwrap_or_default();
            let sent = match records.iter().find_map(sent_create) {
                Some(sent) => Ok(Some(sent)),
                // Recorded before the request was stored: the transaction as it stands is
                // the best there is.
                None if splits.is_empty() => Ok(None),
                None => self
                    .expense_as_it_stands(&transaction, provider_id, &splits)
                    .await
                    .map(Some),
            };
            let found = match sent {
                Ok(sent) => {
                    self.find_unconfirmed_create(transaction_id, provider_id, sent.as_ref())
                        .await
                }
                Err(reason) => Err(reason),
            };
            match found {
                Ok(UnconfirmedCreate::Found(expense_id)) => {
                    SplitSyncRecordRepository::repoint_ids(
                        &self.pool,
                        &record_ids,
                        Some(expense_id),
                        SyncStatus::Pending,
                        None,
                    )?;
                }
                Ok(UnconfirmedCreate::NotThere) => {
                    SplitSyncRecordRepository::clear_create_unconfirmed(&self.pool, &record_ids)?;
                    SplitSyncRecordRepository::set_status_for_ids(
                        &self.pool,
                        &record_ids,
                        SyncStatus::Deleted,
                        None,
                    )?;
                }
                Ok(UnconfirmedCreate::Unsure(message)) => {
                    tracing::warn!("Trashed transaction {}: {}", transaction_id, message);
                    SplitSyncRecordRepository::set_status_for_ids(
                        &self.pool,
                        &record_ids,
                        SyncStatus::Failed,
                        Some(message),
                    )?;
                }
                Err(reason) => {
                    let message = format!(
                        "The sync got no answer when it created the expense, and looking for \
                         that expense to delete it failed: {}",
                        reason
                    );
                    SplitSyncRecordRepository::set_status_for_ids(
                        &self.pool,
                        &record_ids,
                        SyncStatus::Failed,
                        Some(message.clone()),
                    )?;
                    failures.push(message);
                }
            }
        }
        Ok(failures)
    }

    /// Look on the provider for the expense a create without an answer may have left, to
    /// delete it.
    ///
    /// The create sent the title, cost, currency, exact time and every share, so its
    /// expense is the one that has all of them. Sync links on amount and shares alone;
    /// that is not enough to delete on. `sent` is `None` when it is not known.
    async fn find_unconfirmed_create(
        &self,
        transaction_id: Uuid,
        provider_id: Uuid,
        sent: Option<&CreateExternalExpense>,
    ) -> Result<UnconfirmedCreate, String> {
        let candidates = match sent {
            Some(sent) => {
                self.expenses_like_create(transaction_id, provider_id, sent)
                    .await?
            }
            None => None,
        };
        let Some(mut candidates) = candidates else {
            return Ok(UnconfirmedCreate::Unsure(
                "The sync got no answer when it created the expense, and nobody on this split \
                 is linked to the provider any more, so MOC could not look for it. Check the \
                 provider for a leftover expense."
                    .to_string(),
            ));
        };

        if candidates.same.len() == 1 {
            return Ok(UnconfirmedCreate::Found(
                candidates.same.remove(0).external_expense_id,
            ));
        }
        // Two that both fit: one of them is somebody else's.
        let mut similar = candidates.same;
        similar.append(&mut candidates.same_shares);
        similar.append(&mut candidates.same_title);
        let Some(first) = similar.first() else {
            return Ok(UnconfirmedCreate::NotThere);
        };
        let others = match similar.len() {
            1 => String::new(),
            n => format!(" and {} more like it", n - 1),
        };
        Ok(UnconfirmedCreate::Unsure(format!(
            "The sync got no answer when it created the expense. The provider has one that may \
             be it: {}{}. It was not deleted, because it may have been \
             added by hand. If it is a leftover, delete it on the provider.",
            describe_expense(first),
            others
        )))
    }

    /// The provider's expenses that could come from a create that sent `sent`, without those
    /// other transactions own. `None` when `sent` names nobody to look for.
    async fn expenses_like_create(
        &self,
        transaction_id: Uuid,
        provider_id: Uuid,
        sent: &CreateExternalExpense,
    ) -> Result<Option<CreateCandidates>, String> {
        let (provider, credentials) = self
            .provider_and_credentials(provider_id)
            .map_err(|e| e.to_string())?;
        let payer_external_id = extract_external_user_id(&credentials)
            .ok_or_else(|| "Missing external user ID in provider credentials".to_string())?;
        let Some(friend) = sent
            .users
            .iter()
            .find(|u| !u.external_user_id.is_empty() && u.external_user_id != payer_external_id)
        else {
            return Ok(None);
        };
        let sent_shares = shares_by_user(sent.users.iter().map(|u| {
            (
                u.external_user_id.as_str(),
                u.paid_share.as_str(),
                u.owed_share.as_str(),
            )
        }));
        let sent_cost = sent.cost.parse::<BigDecimal>().map_err(|e| e.to_string())?;

        let claimed_by_others =
            SplitSyncRecordRepository::find_expense_ids_linked_to_other_transactions(
                &self.pool,
                transaction_id,
                provider_id,
            )
            .map_err(|e| e.to_string())?;
        let expenses = expenses_around(
            provider.as_ref(),
            &credentials,
            Some(&friend.external_user_id),
            sent.date,
        )
        .await
        .map_err(|e| e.to_string())?;

        let mut candidates = CreateCandidates::default();
        for expense in expenses {
            let same_total = expense.currency_code == sent.currency_code
                && expense.cost.parse::<BigDecimal>().ok().as_ref() == Some(&sent_cost);
            if !same_total || claimed_by_others.contains(&expense.external_expense_id) {
                continue;
            }
            let same_title = expense.description.trim() == sent.description.trim();
            let same_shares = sent_shares.is_some()
                && sent_shares
                    == shares_by_user(expense.users.iter().map(|u| {
                        (
                            u.external_user_id.as_str(),
                            u.paid_share.as_str(),
                            u.owed_share.as_str(),
                        )
                    }));
            let same_time = chrono::DateTime::parse_from_rfc3339(&expense.date)
                .is_ok_and(|date| date.timestamp() == sent.date.timestamp());
            if same_title && same_shares && same_time {
                candidates.same.push(expense);
            } else if same_shares {
                candidates.same_shares.push(expense);
            } else if same_title {
                candidates.same_title.push(expense);
            }
        }
        Ok(Some(candidates))
    }

    /// What a create for the transaction would send now. The group is left out.
    async fn expense_as_it_stands(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits: &[(TransactionSplit, PersonSplitConfig)],
    ) -> Result<CreateExternalExpense, String> {
        let (_, credentials) = self
            .provider_and_credentials(provider_id)
            .map_err(|e| e.to_string())?;
        let payer_external_id = extract_external_user_id(&credentials)
            .ok_or_else(|| "Missing external user ID in provider credentials".to_string())?;
        let account = {
            let mut conn = self.pool.get().map_err(|e| e.to_string())?;
            accounts::table
                .find(transaction.account_id)
                .first::<Account>(&mut conn)
                .map_err(|e| e.to_string())?
        };
        let (users, cost) = self
            .expense_users_and_cost(transaction, &account, splits, &payer_external_id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(CreateExternalExpense {
            description: transaction.title.clone(),
            cost,
            currency_code: account.currency.as_str().to_string(),
            date: transaction.date,
            group_id: None,
            users,
            notes: transaction.notes.clone(),
        })
    }

    /// Before a sync looks for the transaction's expense or creates one: find what an
    /// earlier create without an answer left on the provider, by what THAT create sent, and
    /// bring it up to date (#261). An edit since then means a search by the transaction as
    /// it is now misses it, and the sync would create a second one.
    ///
    /// Linking follows the sync's own rule (amount and shares), with an exact match first.
    ///
    /// Returns the linked expense's id, or `None` when the normal sync should go on.
    async fn adopt_unconfirmed_create(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits: &[(TransactionSplit, PersonSplitConfig)],
        retry_count: i32,
    ) -> ApiResult<Option<String>> {
        let mut records = Vec::new();
        for (split, _) in splits {
            records.extend(SplitSyncRecordRepository::find_by_split_and_provider(
                &self.pool,
                split.id,
                provider_id,
            )?);
        }
        if records.iter().any(|r| r.external_expense_id.is_some()) {
            return Ok(None);
        }
        records.retain(|r| r.create_unconfirmed);
        let Some(sent) = records.iter().find_map(sent_create) else {
            return Ok(None);
        };

        let search_failed = |reason: String| {
            let error = expense_search_error(provider_id, &reason);
            self.record_sync_failure(splits, provider_id, &error, retry_count);
            error
        };
        let candidates = self
            .expenses_like_create(transaction.id, provider_id, &sent)
            .await
            .map_err(search_failed)?
            .unwrap_or_default();

        let Some(expense) = candidates
            .same
            .into_iter()
            .chain(candidates.same_shares)
            .next()
        else {
            let Some(similar) = candidates.same_title.first() else {
                let ids: Vec<Uuid> = records.iter().map(|r| r.id).collect();
                SplitSyncRecordRepository::clear_create_unconfirmed(&self.pool, &ids)?;
                return Ok(None);
            };
            // Same title and total, other shares. While the total and date are unchanged the
            // normal search finds it too, and asks which side is right.
            let now = self
                .expense_as_it_stands(transaction, provider_id, splits)
                .await
                .map_err(ApiError::InternalWithMessage)?;
            if now.cost == sent.cost && now.date == sent.date {
                return Ok(None);
            }
            let error = ApiError::External(format!(
                "An earlier sync got no answer when it created the expense. The provider has \
                 one that may be it, with other shares: {}. Nothing was sent, so there is no \
                 second expense. Delete or rename that one on the provider, then sync again.",
                describe_expense(similar)
            ));
            self.record_sync_failure(splits, provider_id, &error, retry_count);
            return Err(error);
        };

        // Linked but not up to date until the push below says so.
        let expense_id = expense.external_expense_id;
        for (split, _) in splits {
            self.upsert_sync_record(
                split.id,
                provider_id,
                Some(expense_id.clone()),
                SyncStatus::Failed,
                Some("The expense was found but is not up to date yet".to_string()),
                retry_count,
            );
        }
        if let Some(group_id) = sent.group_id {
            let split_ids: Vec<Uuid> = splits.iter().map(|(split, _)| split.id).collect();
            self.record_external_group(&split_ids, provider_id, Some(group_id));
        }
        self.update_splits_group(transaction, provider_id, splits.to_vec())
            .await?;
        Ok(Some(expense_id))
    }

    /// Mirror a restore from the trash onto the split provider (#115).
    ///
    /// Call this AFTER the restore has committed. Per provider, as the owner ruled:
    /// - a provider that can undelete (Splitwise) brings back the ORIGINAL expense,
    ///   same id, history intact;
    /// - a provider that cannot (SplitPro) gets a NEW expense, and every record that
    ///   pointed at the deleted one is re-pointed at the new id together.
    ///
    /// A failure marks the records `failed` with the reason and is returned as an
    /// error. A failed re-create also clears the id, so no record is left pointing
    /// at a deleted expense. Does nothing if the transaction is still in the trash.
    pub async fn on_transaction_restored(&self, transaction_id: Uuid) -> ApiResult<()> {
        self.with_transaction_lock(transaction_id, move |service| async move {
            service.restore_expenses(transaction_id).await
        })
        .await
    }

    async fn restore_expenses(&self, transaction_id: Uuid) -> ApiResult<()> {
        let transaction = self.find_transaction(transaction_id)?;
        if transaction.is_deleted {
            return Ok(());
        }

        let records =
            SplitSyncRecordRepository::find_by_transaction_id(&self.pool, transaction_id)?;
        let targets = records_by_expense(&records, |r| r.status() == SyncStatus::Deleted);

        let mut failures = Vec::new();
        for ((provider_id, expense_id), record_ids) in targets {
            if let Err(message) = self
                .restore_remote_expense(transaction_id, provider_id, &expense_id, &record_ids)
                .await
            {
                failures.push(format!("expense {}: {}", expense_id, message));
            }
        }

        if failures.is_empty() {
            Ok(())
        } else {
            Err(ApiError::External(failures.join("; ")))
        }
    }

    /// Delete the remote expenses a transaction released by being un-split (#109).
    ///
    /// Call this AFTER the edit has committed. `update_transaction` detaches one record
    /// per released expense from its split row (so the split delete could not cascade
    /// it away) and anchors it on the transaction; this deletes each expense on the
    /// provider and marks its record `deleted`. A failed delete marks the record
    /// `failed` with the reason, so the divergence is visible and retryable, and is
    /// returned as an error. An expense that a split links again is left alone.
    pub async fn release_expenses(&self, transaction_id: Uuid) -> ApiResult<()> {
        self.with_transaction_lock(transaction_id, move |service| async move {
            service.delete_released_expenses(transaction_id).await
        })
        .await
    }

    /// The work of [`Self::release_expenses`], for callers that already hold the
    /// transaction's lock.
    async fn delete_released_expenses(&self, transaction_id: Uuid) -> ApiResult<()> {
        let records =
            SplitSyncRecordRepository::find_released_by_transaction_id(&self.pool, transaction_id)?;

        let mut failures = Vec::new();
        for record in records {
            if let Err(message) = self.release_expense(&record).await {
                failures.push(format!(
                    "expense {}: {}",
                    record.external_expense_id.as_deref().unwrap_or("?"),
                    message
                ));
            }
        }

        if failures.is_empty() {
            Ok(())
        } else {
            Err(ApiError::External(failures.join("; ")))
        }
    }

    /// Delete one released expense and record the outcome on its record.
    ///
    /// A record of a create that got no answer names no expense: it is looked for first, by
    /// what the create sent (#261), with the outcomes of [`Self::trace_unconfirmed_creates`].
    async fn release_expense(&self, record: &SplitSyncRecord) -> Result<(), String> {
        let provider_id = record.split_provider_id;
        let settle = |status: SyncStatus, reason: Option<String>| {
            SplitSyncRecordRepository::set_status_for_ids(&self.pool, &[record.id], status, reason)
                .map_err(|e| e.to_string())
        };
        let expense_id = match (&record.external_expense_id, record.released_transaction_id) {
            (Some(expense_id), _) => expense_id.clone(),
            (None, Some(transaction_id)) if record.create_unconfirmed => {
                let sent = sent_create(record);
                match self
                    .find_unconfirmed_create(transaction_id, provider_id, sent.as_ref())
                    .await
                {
                    Ok(UnconfirmedCreate::Found(expense_id)) => {
                        SplitSyncRecordRepository::repoint_ids(
                            &self.pool,
                            &[record.id],
                            Some(expense_id.clone()),
                            SyncStatus::Pending,
                            None,
                        )
                        .map_err(|e| e.to_string())?;
                        expense_id
                    }
                    Ok(UnconfirmedCreate::NotThere) => {
                        SplitSyncRecordRepository::clear_create_unconfirmed(
                            &self.pool,
                            &[record.id],
                        )
                        .map_err(|e| e.to_string())?;
                        settle(SyncStatus::Deleted, None)?;
                        return Ok(());
                    }
                    Ok(UnconfirmedCreate::Unsure(message)) => {
                        tracing::warn!("Un-split transaction {}: {}", transaction_id, message);
                        settle(SyncStatus::Failed, Some(message))?;
                        return Ok(());
                    }
                    Err(reason) => {
                        let message = format!(
                            "The split was removed. Its sync got no answer when it created the \
                             expense, and looking for that expense to delete it failed: {}",
                            reason
                        );
                        settle(SyncStatus::Failed, Some(message.clone()))?;
                        return Err(message);
                    }
                }
            }
            (None, _) => {
                return SplitSyncRecordRepository::delete(&self.pool, record.id)
                    .map_err(|e| e.to_string());
            }
        };

        // Re-splitting the transaction (or a match from another one) may have linked
        // the same expense again before the delete ran. It is in use: never delete it.
        if SplitSyncRecordRepository::is_expense_linked_to_a_split(
            &self.pool,
            provider_id,
            &expense_id,
        )
        .map_err(|e| e.to_string())?
        {
            tracing::info!(
                "Released expense {} is linked to a split again; not deleting it",
                expense_id
            );
            return SplitSyncRecordRepository::delete(&self.pool, record.id)
                .map_err(|e| e.to_string());
        }

        match self.delete_remote_expense(provider_id, &expense_id).await {
            Ok(()) => {
                SplitSyncRecordRepository::set_status_for_ids(
                    &self.pool,
                    &[record.id],
                    SyncStatus::Deleted,
                    None,
                )
                .map_err(|e| e.to_string())?;
                Ok(())
            }
            Err(reason) => {
                let message = format!(
                    "The split was removed, but deleting the expense on the provider failed: {}",
                    reason
                );
                SplitSyncRecordRepository::set_status_for_ids(
                    &self.pool,
                    &[record.id],
                    SyncStatus::Failed,
                    Some(message.clone()),
                )
                .map_err(|e| e.to_string())?;
                Err(message)
            }
        }
    }

    /// Refuse to push, link or pull a transaction that is in the trash (#220).
    ///
    /// Its delete has already removed the remote expense, or is waiting for the lock to
    /// do so. A sync now would bring the expense back for a deleted transaction.
    fn refuse_trashed(transaction: &Transaction) -> ApiResult<()> {
        if transaction.is_deleted {
            return Err(ApiError::Conflict(
                "The transaction is in the trash. Restore it before syncing its splits."
                    .to_string(),
            ));
        }
        Ok(())
    }

    fn find_transaction(&self, transaction_id: Uuid) -> ApiResult<Transaction> {
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        Ok(transactions::table
            .find(transaction_id)
            .first::<Transaction>(&mut conn)?)
    }

    fn find_split(&self, split_id: Uuid) -> ApiResult<TransactionSplit> {
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        Ok(transaction_splits::table
            .find(split_id)
            .first::<TransactionSplit>(&mut conn)?)
    }

    /// Create a split group's group on a provider, with the same members, and link the two
    /// (#125).
    ///
    /// The group's id takes the lock a transaction's id takes elsewhere, for the same
    /// reasons: two requests must not create it twice, and a dropped one must still link
    /// what it created.
    pub async fn create_provider_group(
        &self,
        split_group_id: Uuid,
        provider_id: Uuid,
    ) -> ApiResult<()> {
        self.with_transaction_lock(split_group_id, move |service| async move {
            service
                .create_and_link_group(split_group_id, provider_id)
                .await
        })
        .await
    }

    async fn create_and_link_group(
        &self,
        split_group_id: Uuid,
        provider_id: Uuid,
    ) -> ApiResult<()> {
        let group = repositories::split_group::find_by_id(&self.pool, split_group_id).await?;
        let linked = repositories::split_group_config::find_by_group_and_provider(
            &self.pool,
            split_group_id,
            provider_id,
        )
        .await?;
        if linked.is_some() {
            return Err(ApiError::Conflict(
                "This group is already linked to a provider group".to_string(),
            ));
        }

        let (provider, credentials) = self.provider_and_credentials(provider_id)?;
        let service = provider_name(provider.provider_type());
        let own_id = extract_external_user_id(&credentials).ok_or_else(|| {
            ApiError::BadRequest(format!(
                "Your own {} account is unknown. Please reconnect it.",
                service
            ))
        })?;
        let request = CreateExternalGroup {
            name: group.name,
            members: self
                .group_members_on(split_group_id, provider_id, service)
                .await?,
        };

        let refused = |e: SplitProviderError| match e {
            SplitProviderError::NotSupported(_) => {
                ApiError::BadRequest(format!("Creating a group is not supported for {}", service))
            }
            e => ApiError::External(format!("Could not create the group on {}: {}", service, e)),
        };
        let mut wanted: BTreeSet<&str> = request
            .members
            .iter()
            .map(|m| m.external_user_id.as_str())
            .collect();
        wanted.insert(&own_id);
        let same = |g: &ExternalGroup| {
            let members: BTreeSet<&str> = g
                .members
                .iter()
                .map(|m| m.external_user_id.as_str())
                .collect();
            g.name.trim() == request.name.trim() && members == wanted
        };

        // Friends see every group, so never make a second one. It may be there because the
        // answer to an earlier create was lost.
        let existing = provider.get_groups(&credentials).await.map_err(refused)?;
        if existing.iter().any(same) {
            return Err(ApiError::Conflict(format!(
                "{} already has a group called “{}” with the same people. Link to it instead.",
                service, request.name
            )));
        }

        let created = match provider.create_group(&credentials, request.clone()).await {
            Ok(created) => created,
            // It may have been created all the same. None was there a moment ago, so one
            // that fits now is this one.
            Err(e) if e.may_have_saved() => {
                tracing::warn!("Creating a group got no clear answer: {}", e);
                let now = provider.get_groups(&credentials).await.map_err(|_| {
                    ApiError::External(format!(
                        "{} did not confirm the group, so it may exist. Check there before \
                         trying again.",
                        service
                    ))
                })?;
                now.into_iter().find(same).ok_or_else(|| refused(e))?
            }
            Err(e) => return Err(refused(e)),
        };

        repositories::split_group_config::upsert_config(
            &self.pool,
            NewSplitGroupConfig {
                split_group_id,
                split_provider_id: provider_id,
                external_group_id: created.external_group_id,
            },
        )
        .await?;
        Ok(())
    }

    /// Everyone in a split group as members of a group on this provider. Refused, by name,
    /// when someone is not linked to it.
    async fn group_members_on(
        &self,
        split_group_id: Uuid,
        provider_id: Uuid,
        service: &str,
    ) -> ApiResult<Vec<ExternalGroupMember>> {
        let members = repositories::split_group::list_members(&self.pool, split_group_id).await?;
        if members.is_empty() {
            return Err(ApiError::Validation(
                "Add someone to the group first".to_string(),
            ));
        }
        let person_ids = members.iter().map(|m| m.person_id).collect();
        let links: HashMap<Uuid, String> =
            repositories::person_split_config::find_by_person_ids(&self.pool, person_ids)
                .await?
                .into_iter()
                .filter(|link| link.split_provider_id == provider_id)
                .map(|link| (link.person_id, link.external_user_id))
                .collect();

        let mut linked: Vec<ExternalGroupMember> = Vec::with_capacity(members.len());
        let mut unlinked = Vec::new();
        for member in members {
            let person = repositories::person::find_by_id(&self.pool, member.person_id).await?;
            match links.get(&person.id) {
                // Two people can be linked to one member by hand.
                Some(id) if linked.iter().any(|m| m.external_user_id == *id) => {}
                Some(id) => linked.push(ExternalGroupMember {
                    external_user_id: id.clone(),
                    first_name: person.name,
                    last_name: String::new(),
                }),
                None => unlinked.push(person.name),
            }
        }
        if !unlinked.is_empty() {
            return Err(ApiError::Validation(format!(
                "Link these people to {} first: {}",
                service,
                unlinked.join(", ")
            )));
        }
        Ok(linked)
    }

    /// Load a provider's implementation and its decrypted credentials.
    fn provider_and_credentials(
        &self,
        provider_id: Uuid,
    ) -> ApiResult<(Arc<dyn SplitProvider>, serde_json::Value)> {
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        let provider_model = split_providers::table
            .find(provider_id)
            .first::<SplitProviderModel>(&mut conn)?;

        let provider = self
            .providers
            .get(&provider_model.provider_type)
            .cloned()
            .ok_or_else(|| {
                ApiError::BadRequest(format!(
                    "Unknown provider type: {}",
                    provider_model.provider_type
                ))
            })?;

        let encrypted = provider_model
            .credentials
            .get("encrypted")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                ApiError::InternalWithMessage("Invalid credentials format".to_string())
            })?;

        let credentials = encryption::decrypt_credentials(encrypted).map_err(|e| {
            ApiError::InternalWithMessage(format!("Failed to decrypt credentials: {}", e))
        })?;

        Ok((provider, credentials))
    }

    /// Delete one remote expense. An expense the provider no longer has counts as
    /// deleted: the end state is the one asked for, and it must not be retried.
    async fn delete_remote_expense(
        &self,
        provider_id: Uuid,
        expense_id: &str,
    ) -> Result<(), String> {
        let (provider, credentials) = self
            .provider_and_credentials(provider_id)
            .map_err(|e| e.to_string())?;
        match provider.delete_expense(&credentials, expense_id).await {
            Ok(()) | Err(SplitProviderError::NotFound(_)) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Bring one deleted remote expense back for a restored transaction, by undelete
    /// where the provider supports it, otherwise by creating a new expense and
    /// re-pointing `record_ids` at it. Records the outcome on `record_ids`.
    async fn restore_remote_expense(
        &self,
        transaction_id: Uuid,
        provider_id: Uuid,
        expense_id: &str,
        record_ids: &[Uuid],
    ) -> Result<(), String> {
        let fail = |message: String| -> Result<(), String> {
            SplitSyncRecordRepository::set_status_for_ids(
                &self.pool,
                record_ids,
                SyncStatus::Failed,
                Some(message.clone()),
            )
            .map_err(|e| e.to_string())?;
            Err(message)
        };

        let (provider, credentials) = match self.provider_and_credentials(provider_id) {
            Ok(found) => found,
            Err(e) => {
                return fail(format!(
                    "Restoring the expense on the provider failed: {}",
                    e
                ));
            }
        };

        match provider.undelete_expense(&credentials, expense_id).await {
            Ok(()) => {
                SplitSyncRecordRepository::set_status_for_ids(
                    &self.pool,
                    record_ids,
                    SyncStatus::Synced,
                    None,
                )
                .map_err(|e| e.to_string())?;
                Ok(())
            }
            Err(SplitProviderError::NotSupported(_)) => {
                self.recreate_and_repoint(transaction_id, provider_id, record_ids)
                    .await
            }
            Err(e) => fail(format!(
                "Restoring the expense on the provider failed: {}",
                e
            )),
        }
    }

    /// For a provider with no undelete: create a new expense from the transaction as it
    /// stands, then re-point every record that tracked the deleted expense at the new
    /// id in one statement. On failure the records are marked `failed` and their id is
    /// cleared, because the old id names an expense that is deleted for good.
    async fn recreate_and_repoint(
        &self,
        transaction_id: Uuid,
        provider_id: Uuid,
        record_ids: &[Uuid],
    ) -> Result<(), String> {
        let fail = |message: String| -> Result<(), String> {
            SplitSyncRecordRepository::repoint_ids(
                &self.pool,
                record_ids,
                None,
                SyncStatus::Failed,
                Some(message.clone()),
            )
            .map_err(|e| e.to_string())?;
            Err(message)
        };

        let (transaction, splits_with_configs) = self
            .fetch_transaction_and_splits(transaction_id)
            .await
            .map_err(|e| e.to_string())?;
        let grouped = self.group_splits_by_provider(splits_with_configs);
        let Some(pushed) = grouped.get(&provider_id).filter(|g| !g.is_empty()).cloned() else {
            return fail(
                "Re-creating the expense on the provider failed: no split on this \
                 transaction is mapped to that provider any more"
                    .to_string(),
            );
        };
        let anchor_split_id = pushed[0].0.id;

        if let Err(e) = self
            .sync_splits_group(&transaction, provider_id, pushed)
            .await
        {
            return fail(format!(
                "Re-creating the expense on the provider failed: {}",
                e
            ));
        }

        let new_expense_id = SplitSyncRecordRepository::find_by_split_and_provider(
            &self.pool,
            anchor_split_id,
            provider_id,
        )
        .map_err(|e| e.to_string())?
        .and_then(|record| record.external_expense_id)
        .ok_or_else(|| "The new expense was created but its id was not recorded".to_string())?;

        SplitSyncRecordRepository::repoint_ids(
            &self.pool,
            record_ids,
            Some(new_expense_id),
            SyncStatus::Synced,
            None,
        )
        .map_err(|e| e.to_string())?;

        Ok(())
    }

    /// Retry a failed sync
    ///
    /// The right remote action depends on the transaction's state, not just the
    /// record's: a transaction in the trash retries the remote DELETE (pushing would
    /// bring the expense back for a deleted transaction), and a live transaction whose
    /// linked expense is gone on the provider retries the RESTORE (undelete or
    /// re-create). Everything else keeps the existing push behaviour.
    pub async fn retry_failed_sync(&self, sync_record_id: Uuid) -> ApiResult<SplitSyncRecord> {
        let record = SplitSyncRecordRepository::find_by_id(&self.pool, sync_record_id)?
            .ok_or_else(|| ApiError::NotFound("Sync record not found".to_string()))?;
        let transaction_id = match (record.transaction_split_id, record.released_transaction_id) {
            (Some(split_id), _) => self.find_split(split_id)?.transaction_id,
            (None, Some(released_from)) => released_from,
            (None, None) => {
                return Err(ApiError::NotFound(
                    "The sync record no longer belongs to a transaction".to_string(),
                ));
            }
        };
        self.with_transaction_lock(transaction_id, move |service| async move {
            service.retry_record(sync_record_id).await
        })
        .await
    }

    async fn retry_record(&self, sync_record_id: Uuid) -> ApiResult<SplitSyncRecord> {
        let record = SplitSyncRecordRepository::find_by_id(&self.pool, sync_record_id)?
            .ok_or_else(|| ApiError::NotFound("Sync record not found".to_string()))?;

        // A released record (#109) has no split: its only job is to delete the expense
        // the transaction stopped sharing, so retrying it retries that delete.
        let Some(split_id) = record.transaction_split_id else {
            self.release_expense(&record)
                .await
                .map_err(ApiError::External)?;
            return SplitSyncRecordRepository::find_by_id(&self.pool, sync_record_id)?.ok_or_else(
                || {
                    ApiError::NotFound(
                        "The expense is linked to a transaction again, so it was not deleted"
                            .to_string(),
                    )
                },
            );
        };

        // Fetch transaction and split
        let split = self.find_split(split_id)?;

        let provider_id = record.split_provider_id;

        let (transaction, splits_with_configs) = self
            .fetch_transaction_and_splits(split.transaction_id)
            .await?;

        if transaction.is_deleted {
            self.delete_trashed_expenses(transaction.id).await?;
            return SplitSyncRecordRepository::find_by_id(&self.pool, sync_record_id)?
                .ok_or_else(|| ApiError::NotFound("Sync record not found".to_string()));
        }

        // Only pushes are limited. The deletes above can always be tried again, or the
        // expense would be stuck on the provider (#262).
        let current_retry_count = record.retry_count;

        if current_retry_count >= MAX_RETRY_COUNT {
            return Err(ApiError::BadRequest(
                "Maximum retry count exceeded".to_string(),
            ));
        }

        if let Some(expense_id) = record.external_expense_id.clone() {
            let (provider, credentials) = self.provider_and_credentials(provider_id)?;
            if let Ok(None) = provider.get_expense_by_id(&credentials, &expense_id).await {
                let record_ids: Vec<Uuid> =
                    SplitSyncRecordRepository::find_by_transaction_id(&self.pool, transaction.id)?
                        .into_iter()
                        .filter(|r| {
                            r.split_provider_id == provider_id
                                && r.external_expense_id.as_deref() == Some(expense_id.as_str())
                        })
                        .map(|r| r.id)
                        .collect();
                self.restore_remote_expense(transaction.id, provider_id, &expense_id, &record_ids)
                    .await
                    .map_err(ApiError::External)?;
                return SplitSyncRecordRepository::find_by_id(&self.pool, sync_record_id)?
                    .ok_or_else(|| ApiError::NotFound("Sync record not found".to_string()));
            }
        }

        // Group by provider and retry
        let grouped = self.group_splits_by_provider(splits_with_configs);

        if let Some(splits_group) = grouped.get(&provider_id) {
            if record.external_expense_id.is_some() {
                // The record links a live expense, so the retry re-pushes INTO it.
                // Creating here made a second expense next to the linked one (#153).
                self.push_edit(&transaction, provider_id, splits_group.clone())
                    .await?;
            } else {
                // No expense id is recorded, but the failed attempt may still have
                // reached the provider (a create that timed out). Go through the
                // search-then-create flow so the retry links that expense instead of
                // adding a second one (#37).
                self.sync_provider_bucket(
                    &transaction,
                    provider_id,
                    splits_group.clone(),
                    current_retry_count + 1,
                )
                .await?;
            }
        }

        // Fetch updated record
        let updated_record = SplitSyncRecordRepository::find_by_id(&self.pool, sync_record_id)?
            .ok_or_else(|| ApiError::NotFound("Sync record not found".to_string()))?;

        Ok(updated_record)
    }

    /// Fetch transaction and all its splits with person configs
    async fn fetch_transaction_and_splits(
        &self,
        transaction_id: Uuid,
    ) -> ApiResult<(
        Transaction,
        Vec<(TransactionSplit, Option<PersonSplitConfig>)>,
    )> {
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        // Fetch transaction
        let transaction = transactions::table
            .find(transaction_id)
            .first::<Transaction>(&mut conn)?;

        // Fetch all splits with their person configs
        let splits_with_configs = transaction_splits::table
            .filter(transaction_splits::transaction_id.eq(transaction_id))
            .left_join(
                person_split_configs::table
                    .on(person_split_configs::person_id.eq(transaction_splits::person_id)),
            )
            .select((
                TransactionSplit::as_select(),
                person_split_configs::all_columns.nullable(),
            ))
            .load::<(TransactionSplit, Option<PersonSplitConfig>)>(&mut conn)?;

        Ok((transaction, splits_with_configs))
    }

    /// Group splits by their provider ID.
    ///
    /// A transaction with no split group (or an unmapped one) may hold rows for more
    /// than one provider, so every push path walks EVERY bucket (#153). The map is
    /// ordered so that walk is deterministic; it used to be a `HashMap`, and each
    /// path pushed whichever single bucket `into_iter().next()` happened to yield.
    fn group_splits_by_provider(
        &self,
        splits_with_configs: Vec<(TransactionSplit, Option<PersonSplitConfig>)>,
    ) -> BTreeMap<Uuid, Vec<(TransactionSplit, PersonSplitConfig)>> {
        let mut grouped: BTreeMap<Uuid, Vec<(TransactionSplit, PersonSplitConfig)>> =
            BTreeMap::new();

        for (split, config_opt) in splits_with_configs {
            if let Some(config) = config_opt {
                grouped
                    .entry(config.split_provider_id)
                    .or_insert_with(Vec::new)
                    .push((split, config));
            } else {
                // A split whose person has no provider mapping cannot be bucketed, so
                // it is left out here. It must NEVER be left out of a push, though:
                // `cost` stays the full amount and the payer's owed share is
                // `|amount| - sum(bucketed splits)`, so pushing without it hands this
                // person's share to the payer while the sync reports success (#106).
                // Every path that writes or links an expense calls
                // `refuse_unmapped_splits` first, which turns this into a named,
                // recorded refusal.
                tracing::warn!(
                    "Split {} for person {} has no split provider mapping",
                    split.id,
                    split.person_id
                );
            }
        }

        grouped
    }

    /// Refuse to push (or link) a transaction's expense to `provider_id` while any of
    /// its split rows names a person with no provider mapping at all (#106).
    ///
    /// Without this the row is dropped by `group_splits_by_provider`, the payer's owed
    /// share silently grows by that person's share, and the provider accepts an expense
    /// that disagrees with MOC. So instead: return a validation error naming who is
    /// unmapped, and write a `Failed` sync record carrying that reason for every split
    /// on this transaction, the pushed ones and the unmapped ones, so the refusal shows
    /// in the sync-status UI and not just in a log line. The record's existing expense
    /// id and attempt count are kept.
    ///
    /// A person mapped to a DIFFERENT provider is not "unmapped" here; that row is in
    /// another provider's bucket and the split-group validation handles mixing.
    ///
    /// A repayment is not refused (#363): its expense holds only the parts of the people on
    /// the provider, so leaving someone out changes nobody else's share. It still is when an
    /// expense may already hold the unmapped person's part, which a push would take out.
    fn refuse_unmapped_splits(
        &self,
        transaction_id: Uuid,
        provider_id: Uuid,
        pushed: &[(TransactionSplit, PersonSplitConfig)],
    ) -> ApiResult<()> {
        use crate::models::person::Person;
        use crate::schema::people;

        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let unmapped: Vec<TransactionSplit> = transaction_splits::table
            .filter(transaction_splits::transaction_id.eq(transaction_id))
            .left_join(
                person_split_configs::table
                    .on(person_split_configs::person_id.eq(transaction_splits::person_id)),
            )
            .filter(person_split_configs::id.nullable().is_null())
            .order(transaction_splits::created_at.asc())
            .select(TransactionSplit::as_select())
            .load(&mut conn)?;

        if unmapped.is_empty() {
            return Ok(());
        }

        let (amount, account_type) = transactions::table
            .find(transaction_id)
            .inner_join(accounts::table)
            .select((transactions::amount, accounts::type_))
            .first::<(BigDecimal, AccountType)>(&mut conn)?;
        if is_repayment(&amount, account_type) {
            let mut records = Vec::new();
            for split in &unmapped {
                records.extend(SplitSyncRecordRepository::find_by_split_id(
                    &self.pool, split.id,
                )?);
            }
            records.retain(|r| r.split_provider_id == provider_id);
            let was_sent = records
                .iter()
                .any(|r| r.external_expense_id.is_some() || r.create_unconfirmed);
            if !was_sent {
                // An earlier refusal is over: these people are simply not on the provider.
                let refused: Vec<Uuid> = records.iter().map(|r| r.id).collect();
                SplitSyncRecordRepository::set_status_for_ids(
                    &self.pool,
                    &refused,
                    SyncStatus::Deleted,
                    None,
                )?;
                return Ok(());
            }
        }

        let person_ids: Vec<Uuid> = unmapped.iter().map(|split| split.person_id).collect();
        let names: HashMap<Uuid, String> = people::table
            .filter(people::id.eq_any(&person_ids))
            .load::<Person>(&mut conn)?
            .into_iter()
            .map(|person| (person.id, person.name))
            .collect();

        let provider_type = split_providers::table
            .find(provider_id)
            .select(split_providers::provider_type)
            .first::<SplitProviderType>(&mut conn)?;
        drop(conn);

        let provider_name = match provider_type {
            SplitProviderType::Splitwise => "Splitwise",
            SplitProviderType::SplitPro => "SplitPro",
        };

        let mut unmapped_names: Vec<String> = Vec::new();
        for split in &unmapped {
            // Never a UUID in a message the owner reads; same wording as the other
            // sites that name people in sync errors.
            let name = names
                .get(&split.person_id)
                .cloned()
                .unwrap_or_else(|| "someone no longer in your people list".to_string());
            if !unmapped_names.contains(&name) {
                unmapped_names.push(name);
            }
        }

        let (who, verb) = match unmapped_names.as_slice() {
            [one] => (one.clone(), "has"),
            [rest @ .., last] => (format!("{} and {}", rest.join(", "), last), "have"),
            [] => unreachable!("unmapped is non-empty"),
        };
        let message = format!(
            "{} {} no {} mapping. Link them on the People page, or remove them from this \
             split.",
            who, verb, provider_name
        );

        let affected = pushed
            .iter()
            .map(|(split, _)| split.id)
            .chain(unmapped.iter().map(|split| split.id));
        for split_id in affected {
            let attempts = SplitSyncRecordRepository::find_by_split_and_provider(
                &self.pool,
                split_id,
                provider_id,
            )
            .ok()
            .flatten()
            .map(|existing| existing.retry_count)
            .unwrap_or(0);
            // `None` leaves an existing expense id in place (the update only sets the
            // fields it is given), so a refused re-push keeps its link to the expense.
            self.upsert_sync_record(
                split_id,
                provider_id,
                None,
                SyncStatus::Failed,
                Some(message.clone()),
                attempts,
            );
        }

        Err(ApiError::Validation(message))
    }

    /// Resolve the provider group id to push a transaction's expense into, and refuse
    /// the push if the group cannot be honoured faithfully.
    ///
    /// Returns `Ok(None)` when the expense should be pushed with no group, which is
    /// the case for every free-form split and for a group that has no mapping on this
    /// provider yet. A group with no mapping is a convenience-only group and must not
    /// fail.
    ///
    /// Everything else is an error rather than a degraded push, because the push is
    /// fire-and-forget: `handlers/transactions.rs` only logs a sync failure, so a
    /// "warn and carry on" here would be indistinguishable from silence while the
    /// money landed on the wrong person.
    ///
    /// This function itself only returns the error. Recording it is the CALLER's job:
    /// both call sites write a `Failed` sync record carrying the reason before
    /// propagating, because the normal failure bookkeeping lives in the error arm of
    /// `create_expense`/`update_expense` and a refusal never reaches that arm. Without
    /// that, a refusal would be a 201/200 with nothing but a log line, which is
    /// exactly the silence this validation exists to replace.
    async fn resolve_group_id_for_push(
        &self,
        transaction: &Transaction,
        account_type: AccountType,
        provider_id: Uuid,
        provider: &Arc<dyn SplitProvider>,
        credentials: &serde_json::Value,
        payer_external_id: &str,
        pushed: &[(TransactionSplit, PersonSplitConfig)],
    ) -> ApiResult<Option<i64>> {
        let Some(split_group_id) = transaction.split_group_id else {
            return Ok(None);
        };

        // 1. No mapping for this provider means "no group", not "fail".
        //
        // THIS CHECK COMES FIRST, deliberately. It used to run after the member-mapping
        // check below, which made a group with no provider mapping REFUSE to sync if any
        // member happened to be unmapped. That contradicted this function's own
        // contract, broke behaviour that worked before groups existed (the same people
        // and the same splits sync fine without a group label), and disagreed with the
        // frontend, which shows no warning for an unmapped group. A group with no
        // mapping is a convenience-only group: it pre-fills split rows and nothing more,
        // so it must push exactly as a free-form split does.
        let Some(config) = repositories::split_group_config::find_by_group_and_provider(
            &self.pool,
            split_group_id,
            provider_id,
        )
        .await?
        else {
            return Ok(None);
        };

        // 2. Every split ROW ON THIS TRANSACTION must be mapped to this provider.
        //
        //    Keyed off the rows actually being pushed, NOT the group's current
        //    membership, which is what this used to check and was wrong in both
        //    directions. A person removed from the group but still holding a row was
        //    pushed as a participant without ever being validated, which became the
        //    normal state once membership edits deliberately stopped touching history.
        //    And a group member with no row on this transaction could block the push,
        //    so adding an unmapped person to a group broke syncing for every past
        //    transaction labelled with it, naming someone who was never on it.
        //
        //    What matters is who the provider will be told about. `pushed` holds the
        //    rows that survived `group_splits_by_provider`, which silently drops any
        //    row whose person has no mapping for this provider and rolls their share
        //    onto the payer. So compare the two sets: anything missing from `pushed` is
        //    a share about to vanish.
        //
        //    Since #106 a row mapped NOWHERE is already refused, for every push, by
        //    `refuse_unmapped_splits` before this runs, so in practice only the
        //    "mapped to another provider" case reaches this check.
        //
        //    A repayment has no share to lose: each provider gets the parts of its own
        //    people and nothing of the others' falls to the user (#363).
        let all_rows = if is_repayment(&transaction.amount, account_type) {
            Vec::new()
        } else {
            repositories::transaction::list_splits_for_transaction(&self.pool, transaction.id)
                .await?
        };
        let pushed_ids: std::collections::HashSet<Uuid> =
            pushed.iter().map(|(split, _)| split.id).collect();

        // Distinguish "mapped nowhere" from "mapped to the OTHER provider". Both are
        // absent from `pushed`, but the remedies are opposite: the first needs a
        // mapping, the second already HAS one, and `person_split_configs` is
        // UNIQUE(person_id), so "map them to this provider" could only be obeyed by
        // DESTROYING the mapping they have. A message whose only remedy is destructive
        // is worse than no message.
        let mut unmapped = Vec::new();
        let mut elsewhere = Vec::new();
        for row in &all_rows {
            if pushed_ids.contains(&row.id) {
                continue;
            }
            let name = repositories::person::find_by_id(&self.pool, row.person_id)
                .await
                .map(|person| person.name)
                .unwrap_or_else(|_| {
                    // ⛔ NEVER PUT THE UUID IN THE MESSAGE. These names are joined into the
                    // 422 bodies below, so a missing person record used to put a bare
                    // `a1b2c3d4-...` in front of the owner. Same wording as the three sites in
                    // `transaction_service`, deliberately: four copies of one decision that
                    // disagree are worse than four that agree.
                    tracing::warn!(
                        "split names person {}, whose record could not be read",
                        row.person_id
                    );
                    "someone no longer in your people list".to_string()
                });
            match repositories::person_split_config::find_by_person_id(&self.pool, row.person_id)
                .await?
            {
                Some(_) => elsewhere.push(name),
                None => unmapped.push(name),
            }
        }
        if !elsewhere.is_empty() {
            return Err(ApiError::Validation(format!(
                "This transaction's splits span more than one split provider: {} are \
                 mapped to a different provider than this group. One transaction can \
                 only sync to one provider, so either move this group's mapping, or \
                 split with people who share a provider.",
                elsewhere.join(", ")
            )));
        }
        if !unmapped.is_empty() {
            return Err(ApiError::Validation(format!(
                "Cannot sync this split group: {} are on this transaction but have no \
                 split provider mapping, so their share would silently fall to you. Map \
                 them, or remove their split, before syncing.",
                unmapped.join(", ")
            )));
        }

        // The external ids the provider will actually be told about.
        let member_external_ids: Vec<String> = pushed
            .iter()
            .map(|(_, config)| config.external_user_id.clone())
            .collect();

        // 3. The stored id has to be a number the provider will accept. A value that
        //    does not parse is a hard error naming the group, never a silent `None`
        //    that would file the expense in the ungrouped bucket.
        let external_group_id: i64 = config.external_group_id.parse().map_err(|_| {
            ApiError::Validation(format!(
                "Split group is mapped to '{}', which is not a valid provider group id. \
                 Re-pick the group mapping.",
                config.external_group_id
            ))
        })?;

        // 4. The group must still exist on the provider and must contain everyone.
        //    Splitwise mis-files or rejects an expense whose users are not in the
        //    group, and that failure surfaces as a successful-looking sync.
        let provider_groups = match self
            .provider_groups(provider_id, provider, credentials)
            .await
        {
            Ok(groups) => groups,
            Err(SplitProviderError::NotSupported(_)) => {
                return Err(ApiError::Validation(
                    "This provider cannot list its groups, so a split group mapping \
                     cannot be verified before pushing. Remove the group mapping for \
                     this provider."
                        .to_string(),
                ));
            }
            Err(e) => {
                return Err(ApiError::External(format!(
                    "Failed to read provider groups: {}",
                    e
                )));
            }
        };

        let provider_group = provider_groups
            .iter()
            .find(|group| group.external_group_id == config.external_group_id)
            .ok_or_else(|| {
                ApiError::Validation(format!(
                    "The mapped provider group '{}' no longer exists or is not visible. \
                     Re-pick the group mapping.",
                    config.external_group_id
                ))
            })?;

        let provider_member_ids: std::collections::HashSet<&str> = provider_group
            .members
            .iter()
            .map(|member| member.external_user_id.as_str())
            .collect();

        let missing: Vec<&str> = member_external_ids
            .iter()
            .map(|id| id.as_str())
            .filter(|id| !provider_member_ids.contains(id))
            .collect();
        if !missing.is_empty() {
            return Err(ApiError::Validation(format!(
                "These people are on this transaction but not in the provider group \
                 '{}': {}. Add them to the provider group before syncing.",
                provider_group.name,
                missing.join(", ")
            )));
        }

        // 5. The payer is a member of the split too — their share is the remainder
        //    MOC never stores — so they must be in the provider group as well.
        if !provider_member_ids.contains(payer_external_id) {
            return Err(ApiError::Validation(format!(
                "You are not a member of the provider group '{}', so the expense \
                 cannot be filed there.",
                provider_group.name
            )));
        }

        Ok(Some(external_group_id))
    }

    /// Sync a group of splits to a provider (create expense)
    async fn sync_splits_group(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits: Vec<(TransactionSplit, PersonSplitConfig)>,
    ) -> ApiResult<()> {
        self.sync_splits_group_with_retry_count(transaction, provider_id, splits, 0)
            .await
    }

    /// Sync a group of splits to a provider with a specific retry count
    async fn sync_splits_group_with_retry_count(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits: Vec<(TransactionSplit, PersonSplitConfig)>,
        retry_count: i32,
    ) -> ApiResult<()> {
        // Never create an expense that leaves out an unmapped person (#106).
        self.refuse_unmapped_splits(transaction.id, provider_id, &splits)?;

        // Fetch provider
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        let provider_model = split_providers::table
            .find(provider_id)
            .first::<SplitProviderModel>(&mut conn)?;

        // Get provider implementation
        let provider = self
            .providers
            .get(&provider_model.provider_type)
            .ok_or_else(|| {
                ApiError::BadRequest(format!(
                    "Unknown provider type: {}",
                    provider_model.provider_type
                ))
            })?;

        // Decrypt credentials
        let encrypted = provider_model
            .credentials
            .get("encrypted")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                ApiError::InternalWithMessage("Invalid credentials format".to_string())
            })?;

        let credentials = encryption::decrypt_credentials(encrypted).map_err(|e| {
            ApiError::InternalWithMessage(format!("Failed to decrypt credentials: {}", e))
        })?;

        // Get the payer's external user ID from the provider credentials
        // (the authenticated user who paid the full amount)
        let payer_external_id = extract_external_user_id(&credentials).ok_or_else(|| {
            ApiError::InternalWithMessage(
                "Missing external user ID in provider credentials".to_string(),
            )
        })?;

        // Fetch account to get currency code and type
        let account = accounts::table
            .find(transaction.account_id)
            .first::<Account>(&mut conn)?;
        drop(conn);

        let (users, expense_cost) = self
            .expense_users_and_cost(transaction, &account, &splits, &payer_external_id)
            .await?;

        // Resolve and validate the split group BEFORE building the payload, so a
        // group that cannot be honoured never reaches the provider.
        //
        // A refusal is recorded as a Failed sync record first. It never reaches the
        // error arm below, which is where failures are normally written, so without
        // this the caller would get a 201 and the only trace would be a log line.
        let group_id = match self
            .resolve_group_id_for_push(
                transaction,
                account.account_type,
                provider_id,
                provider,
                &credentials,
                &payer_external_id,
                &splits,
            )
            .await
        {
            Ok(group_id) => group_id,
            Err(e) => {
                for (split, _) in &splits {
                    // Preserve the existing attempt count, not the `retry_count`
                    // argument, which is 0 on every call from `sync_splits_group`.
                    // Writing 0 left MAX_RETRY_COUNT decorative on this path: a
                    // permanent refusal reset the counter on every attempt. The update
                    // arm was fixed first; this is the other half. Retrying is manual
                    // only (`POST /splits/:id/retry-sync`); nothing sweeps failures.
                    let attempts = SplitSyncRecordRepository::find_by_split_and_provider(
                        &self.pool,
                        split.id,
                        provider_id,
                    )
                    .ok()
                    .flatten()
                    .map(|existing| existing.retry_count)
                    .unwrap_or(retry_count);

                    self.upsert_sync_record(
                        split.id,
                        provider_id,
                        None,
                        SyncStatus::Failed,
                        Some(e.to_string()),
                        attempts,
                    );
                }
                return Err(e);
            }
        };

        // Create expense request
        let request = CreateExternalExpense {
            description: transaction.title.clone(),
            cost: expense_cost,
            currency_code: account.currency.as_str().to_string(),
            date: transaction.date,
            group_id,
            users,
            notes: transaction.notes.clone(),
        };

        // Call provider to create expense
        let split_ids: Vec<Uuid> = splits.iter().map(|(split, _)| split.id).collect();
        match provider.create_expense(&credentials, request.clone()).await {
            Ok(result) => {
                let expense_id = result.external_expense_id;
                let released = SplitSyncRecordRepository::record_create(
                    &self.pool,
                    transaction.id,
                    &split_ids,
                    provider_id,
                    CreateOutcome::Created {
                        external_expense_id: expense_id.clone(),
                        external_group_id: group_id.map(|id| id.to_string()),
                    },
                    retry_count,
                )
                .inspect_err(|e| {
                    tracing::error!(
                        "Expense {} was created for transaction {} but not recorded: {}",
                        expense_id,
                        transaction.id,
                        e
                    );
                })?;
                match released {
                    None => Ok(()),
                    // An edit removed the splits while the create was running (#272).
                    // Whatever it put in their place is pushed by its own sync, which is
                    // waiting for the lock and also retries a delete that fails here.
                    Some(record) => {
                        self.release_expense(&record)
                            .await
                            .map_err(ApiError::External)?;
                        Err(ApiError::Conflict(
                            "The split was removed while it was being synced, so its expense \
                             was deleted again."
                                .to_string(),
                        ))
                    }
                }
            }
            Err(e) => {
                let error = ApiError::External(format!("Failed to create expense: {}", e));
                // The expense may be there all the same. Remember that and what was sent, so
                // deleting (#240) or editing (#261) the transaction looks for it.
                let unconfirmed = e.may_have_saved().then(|| serde_json::json!(request));
                match SplitSyncRecordRepository::record_create(
                    &self.pool,
                    transaction.id,
                    &split_ids,
                    provider_id,
                    CreateOutcome::Failed {
                        reason: e.to_string(),
                        unconfirmed,
                    },
                    retry_count,
                ) {
                    Ok(None) => Err(error),
                    Ok(Some(record)) => {
                        self.release_expense(&record)
                            .await
                            .map_err(ApiError::External)?;
                        Err(error)
                    }
                    Err(e) => {
                        tracing::error!(
                            "Failed to record the failed create for splits {:?}: {}",
                            split_ids,
                            e
                        );
                        Err(error)
                    }
                }
            }
        }
    }

    /// Who paid and who owes what on the expense a push sends for `splits`, and its cost.
    async fn expense_users_and_cost(
        &self,
        transaction: &Transaction,
        account: &Account,
        splits: &[(TransactionSplit, PersonSplitConfig)],
        payer_external_id: &str,
    ) -> ApiResult<(Vec<ExpenseUser>, String)> {
        // Build expense users — swap payer for DEBT account transactions
        let is_debt = account.account_type == crate::types::AccountType::Debt;
        if is_debt {
            // Fetch debt metadata for full expense details
            let debt_meta = repositories::debt_transaction_metadata::find_by_transaction_id(
                &self.pool,
                transaction.id,
            )
            .await?;

            if let Some(meta) = debt_meta {
                if let Some(ref participants_json) = meta.expense_participants {
                    // Use full expense details from metadata
                    let participants: Vec<ExpenseParticipantInput> =
                        serde_json::from_value(participants_json.clone()).unwrap_or_default();
                    let cost = format!("{:.2}", meta.total_cost);
                    let users = expense_users_from_participants(&participants, &cost);
                    Ok((users, cost))
                } else {
                    // No participants — fall back to simple debt expense users
                    let users =
                        self.build_debt_expense_users(transaction, splits, payer_external_id)?;
                    Ok((users, transaction.amount.abs().to_string()))
                }
            } else {
                let users =
                    self.build_debt_expense_users(transaction, splits, payer_external_id)?;
                Ok((users, transaction.amount.abs().to_string()))
            }
        } else if is_repayment(&transaction.amount, account.account_type) {
            // Each person paid their own part. The rest of the payment, and the parts of
            // people who are not on this provider, are not in this expense (#363).
            let repaid = Self::as_expense(transaction, account.currency, splits);
            let users = repaid
                .shares(payer_external_id)
                .into_iter()
                .map(|share| ExpenseUser {
                    external_user_id: share.external_user_id,
                    paid_share: format!("{:.2}", share.paid),
                    owed_share: format!("{:.2}", share.owed),
                })
                .collect();
            Ok((users, format!("{:.2}", repaid.cost())))
        } else {
            let users = self.build_expense_users(transaction, splits, payer_external_id)?;
            Ok((users, transaction.amount.abs().to_string()))
        }
    }

    /// Update a group of splits on a provider (update expense)
    async fn update_splits_group(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits: Vec<(TransactionSplit, PersonSplitConfig)>,
    ) -> ApiResult<()> {
        self.update_splits_group_keeping(transaction, provider_id, splits, None)
            .await
    }

    /// [`Self::update_splits_group`], with the cost and the shares of `keep` when it is set.
    async fn update_splits_group_keeping(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits: Vec<(TransactionSplit, PersonSplitConfig)>,
        keep: Option<ExternalExpenseDetail>,
    ) -> ApiResult<()> {
        // Never rewrite an expense so that it leaves out an unmapped person (#106).
        self.refuse_unmapped_splits(transaction.id, provider_id, &splits)?;

        // Find the linked expense on ANY split of this bucket, not only the first: a
        // row an edit added has no record, and reading only the first split would
        // then fail the push of an expense that is linked (#153).
        if splits.is_empty() {
            return Err(ApiError::BadRequest(
                "No splits provided for update".to_string(),
            ));
        }
        let mut external_expense_id = None;
        for (split, _) in &splits {
            let record = SplitSyncRecordRepository::find_by_split_and_provider(
                &self.pool,
                split.id,
                provider_id,
            )?;
            if let Some(id) = record.and_then(|record| record.external_expense_id) {
                external_expense_id = Some(id);
                break;
            }
        }
        let external_expense_id = external_expense_id
            .ok_or_else(|| ApiError::BadRequest("No external expense ID found".to_string()))?;

        // Fetch provider
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        let provider_model = split_providers::table
            .find(provider_id)
            .first::<SplitProviderModel>(&mut conn)?;

        // Get provider implementation
        let provider = self
            .providers
            .get(&provider_model.provider_type)
            .ok_or_else(|| {
                ApiError::BadRequest(format!(
                    "Unknown provider type: {}",
                    provider_model.provider_type
                ))
            })?;

        // Decrypt credentials
        let encrypted = provider_model
            .credentials
            .get("encrypted")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                ApiError::InternalWithMessage("Invalid credentials format".to_string())
            })?;

        let credentials = encryption::decrypt_credentials(encrypted).map_err(|e| {
            ApiError::InternalWithMessage(format!("Failed to decrypt credentials: {}", e))
        })?;

        // Get the payer's external user ID from the provider credentials
        let payer_external_id = extract_external_user_id(&credentials).ok_or_else(|| {
            ApiError::InternalWithMessage(
                "Missing external user ID in provider credentials".to_string(),
            )
        })?;

        // Fetch account to detect DEBT type
        let account = accounts::table
            .find(transaction.account_id)
            .first::<Account>(&mut conn)?;
        drop(conn);

        let (users, expense_cost, currency) = match keep {
            Some(expense) => (
                expense
                    .users
                    .into_iter()
                    .map(|user| ExpenseUser {
                        external_user_id: user.external_user_id,
                        paid_share: user.paid_share,
                        owed_share: user.owed_share,
                    })
                    .collect(),
                expense.cost,
                expense.currency_code,
            ),
            None => {
                let (users, cost) = self
                    .expense_users_and_cost(transaction, &account, &splits, &payer_external_id)
                    .await?;
                (users, cost, account.currency.as_str().to_string())
            }
        };

        // Resolve and validate the split group on the update path too.
        //
        // This matters more than it looks: `UpdateExternalExpense` had no group field
        // at all, and SplitPro's `update_expense` sent `groupId: null` unconditionally,
        // so a grouped expense was moved OUT of its group by any edit. The update
        // handler re-pushes on every PUT, so that was one request away.
        let group_id = match self
            .resolve_group_id_for_push(
                transaction,
                account.account_type,
                provider_id,
                provider,
                &credentials,
                &payer_external_id,
                &splits,
            )
            .await
        {
            Ok(group_id) => group_id,
            Err(e) => {
                for (split, _) in &splits {
                    // Preserve the existing attempt count rather than resetting it.
                    //
                    // Writing 0 here defeated `MAX_RETRY_COUNT`: a PERMANENT refusal
                    // (a member who will never be mapped) would be retried without
                    // limit by anything that retries failed records, because every
                    // attempt put the counter back to zero.
                    let attempts = SplitSyncRecordRepository::find_by_split_and_provider(
                        &self.pool,
                        split.id,
                        provider_id,
                    )
                    .ok()
                    .flatten()
                    .map(|existing| existing.retry_count)
                    .unwrap_or(0);

                    self.upsert_sync_record(
                        split.id,
                        provider_id,
                        Some(external_expense_id.clone()),
                        SyncStatus::Failed,
                        Some(e.to_string()),
                        attempts,
                    );
                }
                return Err(e);
            }
        };

        // Clearing the split group moves the expense out of the provider group, but
        // only out of a group MOC itself put it in (#111). An expense whose records
        // know of no group was pushed ungrouped (or before this was recorded) and may
        // have been grouped by hand on the provider, which an edit must not undo.
        let previous_group = splits.iter().find_map(|(split, _)| {
            SplitSyncRecordRepository::find_by_split_and_provider(&self.pool, split.id, provider_id)
                .ok()
                .flatten()
                .and_then(|record| record.external_group_id)
        });
        let remove_from_group = group_id.is_none() && previous_group.is_some();

        // Create update request
        let request = UpdateExternalExpense {
            description: Some(transaction.title.clone()),
            cost: Some(expense_cost),
            currency_code: Some(currency),
            date: Some(transaction.date),
            group_id,
            remove_from_group,
            users: Some(users),
            notes: transaction.notes.clone(),
        };

        // Call provider to update expense
        match provider
            .update_expense(&credentials, &external_expense_id, request)
            .await
        {
            Ok(_) => {
                let split_ids: Vec<Uuid> = splits.iter().map(|(split, _)| split.id).collect();
                self.record_external_group(&split_ids, provider_id, group_id);

                // Update all sync records for this provider
                for (split, _) in splits {
                    if let Ok(Some(record)) = SplitSyncRecordRepository::find_by_split_and_provider(
                        &self.pool,
                        split.id,
                        provider_id,
                    ) {
                        let update = UpdateSplitSyncRecord {
                            external_expense_id: None,
                            sync_status: Some(SyncStatus::Synced.as_str().to_string()),
                            last_sync_at: Some(Utc::now()),
                            last_error: None,
                            retry_count: None,
                        };

                        if let Err(e) =
                            SplitSyncRecordRepository::update(&self.pool, record.id, update)
                        {
                            tracing::error!(
                                "Failed to update sync record for split {}: {}",
                                split.id,
                                e
                            );
                        }
                    }
                }

                Ok(())
            }
            Err(e) => {
                // Update sync records with error
                for (split, _) in splits {
                    if let Ok(Some(record)) = SplitSyncRecordRepository::find_by_split_and_provider(
                        &self.pool,
                        split.id,
                        provider_id,
                    ) {
                        let update = UpdateSplitSyncRecord {
                            external_expense_id: None,
                            sync_status: Some(SyncStatus::Failed.as_str().to_string()),
                            last_sync_at: Some(Utc::now()),
                            last_error: Some(e.to_string()),
                            retry_count: Some(record.retry_count + 1),
                        };

                        if let Err(e) =
                            SplitSyncRecordRepository::update(&self.pool, record.id, update)
                        {
                            tracing::error!(
                                "Failed to update failed sync record for split {}: {}",
                                split.id,
                                e
                            );
                        }
                    }
                }

                Err(ApiError::External(format!(
                    "Failed to update expense: {}",
                    e
                )))
            }
        }
    }

    /// Delete an expense from a provider
    async fn delete_expense(&self, provider_id: Uuid, external_expense_id: &str) -> ApiResult<()> {
        // Fetch provider
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        let provider_model = split_providers::table
            .find(provider_id)
            .first::<SplitProviderModel>(&mut conn)?;

        // Get provider implementation
        let provider = self
            .providers
            .get(&provider_model.provider_type)
            .ok_or_else(|| {
                ApiError::BadRequest(format!(
                    "Unknown provider type: {}",
                    provider_model.provider_type
                ))
            })?;

        // Decrypt credentials
        let encrypted = provider_model
            .credentials
            .get("encrypted")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                ApiError::InternalWithMessage("Invalid credentials format".to_string())
            })?;

        let credentials = encryption::decrypt_credentials(encrypted).map_err(|e| {
            ApiError::InternalWithMessage(format!("Failed to decrypt credentials: {}", e))
        })?;

        // Call provider to delete expense
        provider
            .delete_expense(&credentials, external_expense_id)
            .await
            .map_err(|e| ApiError::External(format!("Failed to delete expense: {}", e)))?;

        Ok(())
    }

    /// Remember which provider group the expense now sits in on every record of
    /// `split_ids` for this provider (`None` = pushed with no group), so a later push
    /// knows whether clearing the split group must move it out (#111). Best effort,
    /// like the rest of the record bookkeeping here: a failure is logged.
    fn record_external_group(&self, split_ids: &[Uuid], provider_id: Uuid, group_id: Option<i64>) {
        let record_ids: Vec<Uuid> = split_ids
            .iter()
            .filter_map(|split_id| {
                SplitSyncRecordRepository::find_by_split_and_provider(
                    &self.pool,
                    *split_id,
                    provider_id,
                )
                .ok()
                .flatten()
                .map(|record| record.id)
            })
            .collect();
        if let Err(e) = SplitSyncRecordRepository::set_external_group_for_ids(
            &self.pool,
            &record_ids,
            group_id.map(|id| id.to_string()),
        ) {
            tracing::error!(
                "Failed to record the provider group on sync records {:?}: {}",
                record_ids,
                e
            );
        }
    }

    /// Upsert a sync record: update if exists, create if not
    ///
    /// This avoids unique constraint violations when retrying failed syncs.
    fn upsert_sync_record(
        &self,
        split_id: Uuid,
        provider_id: Uuid,
        external_expense_id: Option<String>,
        status: SyncStatus,
        last_error: Option<String>,
        retry_count: i32,
    ) {
        // Check if a record already exists for this split+provider
        match SplitSyncRecordRepository::find_by_split_and_provider(
            &self.pool,
            split_id,
            provider_id,
        ) {
            Ok(Some(existing)) => {
                // Update existing record
                let update = UpdateSplitSyncRecord {
                    external_expense_id: external_expense_id.clone(),
                    sync_status: Some(status.as_str().to_string()),
                    last_sync_at: Some(Utc::now()),
                    last_error,
                    retry_count: Some(retry_count),
                };
                if let Err(e) = SplitSyncRecordRepository::update(&self.pool, existing.id, update) {
                    tracing::error!("Failed to update sync record for split {}: {}", split_id, e);
                }
            }
            Ok(None) => {
                // Create new record
                let new_record = NewSplitSyncRecord {
                    transaction_split_id: split_id,
                    split_provider_id: provider_id,
                    external_expense_id,
                    sync_status: status.as_str().to_string(),
                    last_sync_at: Some(Utc::now()),
                    last_error,
                    retry_count,
                };
                if let Err(e) = SplitSyncRecordRepository::create(&self.pool, new_record) {
                    tracing::error!("Failed to create sync record for split {}: {}", split_id, e);
                }
            }
            Err(e) => {
                tracing::error!(
                    "Failed to look up sync record for split {}: {}",
                    split_id,
                    e
                );
            }
        }
    }

    /// Mark every split of a bucket `failed` with the reason, keeping any expense id
    /// already recorded.
    fn record_sync_failure(
        &self,
        splits_group: &[(TransactionSplit, PersonSplitConfig)],
        provider_id: Uuid,
        error: &ApiError,
        retry_count: i32,
    ) {
        for (split, _) in splits_group {
            self.upsert_sync_record(
                split.id,
                provider_id,
                None,
                SyncStatus::Failed,
                Some(error.to_string()),
                retry_count,
            );
        }
    }

    /// Build expense users from transaction and splits
    ///
    /// The payer is the transaction owner (user who paid the full amount)
    /// Each split represents an amount owed by that person.
    /// All amounts are sent as absolute values since Splitwise requires cost >= 0.
    fn build_expense_users(
        &self,
        transaction: &Transaction,
        splits: &[(TransactionSplit, PersonSplitConfig)],
        payer_external_id: &str,
    ) -> ApiResult<Vec<ExpenseUser>> {
        let mut users = Vec::new();

        // Use absolute value of transaction amount (expenses are stored as negative)
        let abs_amount = transaction.amount.abs();

        // Calculate total split amount (what others owe), also as absolute values
        let total_split: BigDecimal = splits.iter().map(|(s, _)| s.amount.abs()).sum();

        // Payer paid the full amount and owes their own share
        // (total amount minus what others owe)
        let payer_owed = &abs_amount - &total_split;

        users.push(ExpenseUser {
            external_user_id: payer_external_id.to_string(),
            paid_share: abs_amount.to_string(),
            owed_share: payer_owed.to_string(),
        });

        // Each split person owes their split amount (absolute) and paid nothing
        for (split, config) in splits {
            users.push(ExpenseUser {
                external_user_id: config.external_user_id.clone(),
                paid_share: "0.00".to_string(),
                owed_share: split.amount.abs().to_string(),
            });
        }

        Ok(users)
    }

    /// Build expense users for a DEBT account transaction (paid by others).
    ///
    /// In this case, the **friend** (split person) is the payer, and the current user
    /// owes their share. The total cost on Splitwise equals the user's owed share
    /// (since that's the amount of the DEBT transaction).
    ///
    /// For a debt transaction of -50 EUR (friend paid, I owe 50):
    /// - Friend: paid_share = 50, owed_share = 0
    /// - Current user: paid_share = 0, owed_share = 50
    fn build_debt_expense_users(
        &self,
        transaction: &Transaction,
        splits: &[(TransactionSplit, PersonSplitConfig)],
        current_user_external_id: &str,
    ) -> ApiResult<Vec<ExpenseUser>> {
        let mut users = Vec::new();

        // The transaction amount is the user's owed share (stored as negative for expenses)
        let abs_amount = transaction.amount.abs();

        // For debt transactions, there's typically one split — the payer (friend).
        // The friend paid the full amount and owes nothing (or their own share if it's a group expense).
        // The current user paid nothing and owes the full transaction amount.
        for (_split, config) in splits {
            // The split person (friend) is the payer
            // paid_share = full amount, owed_share = 0 (they don't owe themselves)
            users.push(ExpenseUser {
                external_user_id: config.external_user_id.clone(),
                paid_share: abs_amount.to_string(),
                owed_share: "0.00".to_string(),
            });
        }

        // Current user owes the full amount and paid nothing
        users.push(ExpenseUser {
            external_user_id: current_user_external_id.to_string(),
            paid_share: "0.00".to_string(),
            owed_share: abs_amount.to_string(),
        });

        Ok(users)
    }

    /// Find matching expenses on the split provider for a transaction
    ///
    /// Searches the provider for expenses that match the transaction's amount and date.
    /// Returns a list of potential matches with their user details, or an error when a
    /// provider could not be searched: "could not look" is not "nothing there" (#37).
    pub async fn find_split_match(
        &self,
        transaction_id: Uuid,
    ) -> ApiResult<Vec<ExternalExpenseDetail>> {
        let (transaction, splits_with_configs) =
            self.fetch_transaction_and_splits(transaction_id).await?;

        if splits_with_configs.is_empty() {
            return Err(ApiError::BadRequest(
                "Transaction has no splits to match".to_string(),
            ));
        }

        // Group by provider
        let grouped = self.group_splits_by_provider(splits_with_configs);

        let mut all_matches: Vec<ExternalExpenseDetail> = Vec::new();

        for (provider_id, splits_group) in grouped {
            all_matches.extend(
                self.find_split_match_on_provider(&transaction, provider_id, &splits_group)
                    .await?,
            );
        }

        Ok(all_matches)
    }

    /// `find_split_match` for ONE provider bucket. The sync flow matches each bucket
    /// only against its own provider's expenses: a SplitPro expense compared with the
    /// Splitwise rows can never line up, and would be reported as a mismatch (#153).
    async fn find_split_match_on_provider(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits_group: &[(TransactionSplit, PersonSplitConfig)],
    ) -> ApiResult<Vec<ExternalExpenseDetail>> {
        let mut all_matches: Vec<ExternalExpenseDetail> = Vec::new();
        {
            // An external expense may back at most ONE local transaction, so drop any
            // candidate another transaction has already claimed. Mirrors the inbound
            // guard in `sync_external_expense`. This transaction's own linked expense
            // stays eligible, which keeps re-sync after an edit working.
            let claimed_by_others =
                SplitSyncRecordRepository::find_expense_ids_linked_to_other_transactions(
                    &self.pool,
                    transaction.id,
                    provider_id,
                )?;

            // Fetch provider credentials
            let mut conn = self.pool.get().map_err(|e| {
                tracing::error!("Failed to get DB connection: {}", e);
                ApiError::Internal
            })?;
            let provider_model = split_providers::table
                .find(provider_id)
                .first::<SplitProviderModel>(&mut conn)?;
            let account = accounts::table
                .find(transaction.account_id)
                .first::<Account>(&mut conn)?;

            let provider = self
                .providers
                .get(&provider_model.provider_type)
                .ok_or_else(|| {
                    ApiError::BadRequest(format!(
                        "Unknown provider type: {}",
                        provider_model.provider_type
                    ))
                })?;

            let encrypted = provider_model
                .credentials
                .get("encrypted")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    ApiError::InternalWithMessage("Invalid credentials format".to_string())
                })?;

            let credentials = encryption::decrypt_credentials(encrypted).map_err(|e| {
                ApiError::InternalWithMessage(format!("Failed to decrypt credentials: {}", e))
            })?;

            // Get the first friend's external ID to filter expenses
            let friend_id = splits_group
                .first()
                .map(|(_, config)| config.external_user_id.clone());

            match expenses_around(
                provider.as_ref(),
                &credentials,
                friend_id.as_deref(),
                transaction.date,
            )
            .await
            {
                Ok(expenses) => {
                    // Filter by the cost a push would send (numeric) in the same currency,
                    // and exclude expenses already claimed by another transaction
                    let local_cost = if is_repayment(&transaction.amount, account.account_type) {
                        Self::as_expense(transaction, account.currency, splits_group).cost()
                    } else {
                        transaction.amount.abs()
                    };
                    for expense in expenses {
                        let cost_matches = expense
                            .cost
                            .parse::<BigDecimal>()
                            .map(|c| c == local_cost)
                            .unwrap_or(false)
                            && expense.currency_code == account.currency.as_str();
                        if cost_matches && !claimed_by_others.contains(&expense.external_expense_id)
                        {
                            all_matches.push(expense);
                        }
                    }
                }
                Err(e) => return Err(expense_search_error(provider_id, &e)),
            }
        }

        Ok(all_matches)
    }

    /// Single entry point for syncing a transaction's splits with the external provider.
    ///
    /// Flow:
    /// 1. If already linked to an external expense -> fetch it and compare splits
    ///    - If splits match -> "synced" (already in sync)
    ///    - If splits differ -> "mismatch" (returns both sides' details)
    /// 2. If not linked -> search provider for matching expenses (same amount, ±3 days)
    ///    - If exact match found -> "linked" (auto-links)
    ///    - If amount matches but splits differ -> "mismatch"
    ///    - If no match -> "created" (creates new expense)
    ///    - If the search itself fails -> error plus a failed sync record, and nothing
    ///      is created, because the expense may already be there (#37)
    ///
    /// # Returns
    ///
    /// JSON value with `status` field: "synced", "linked", "created", or "mismatch"
    pub async fn sync_transaction(&self, transaction_id: Uuid) -> ApiResult<serde_json::Value> {
        self.with_transaction_lock(transaction_id, move |service| async move {
            service.sync_buckets(transaction_id, None, true).await
        })
        .await
    }

    /// [`Self::sync_transaction`] as part of saving a transaction, not asked for by hand:
    /// what the user keeps here on every provider is not sent (#365).
    pub async fn sync_after_save(&self, transaction_id: Uuid) -> ApiResult<serde_json::Value> {
        self.with_transaction_lock(transaction_id, move |service| async move {
            service.sync_buckets(transaction_id, None, false).await
        })
        .await
    }

    /// [`Self::sync_transaction`] for one of the providers the transaction is split on. The
    /// expenses on the others are left as they are.
    pub async fn sync_transaction_on(
        &self,
        transaction_id: Uuid,
        provider_type: SplitProviderType,
    ) -> ApiResult<serde_json::Value> {
        self.with_transaction_lock(transaction_id, move |service| async move {
            service
                .sync_buckets(transaction_id, Some(provider_type), true)
                .await
        })
        .await
    }

    async fn sync_buckets(
        &self,
        transaction_id: Uuid,
        only: Option<SplitProviderType>,
        by_hand: bool,
    ) -> ApiResult<serde_json::Value> {
        let (transaction, splits_with_configs) =
            self.fetch_transaction_and_splits(transaction_id).await?;
        Self::refuse_trashed(&transaction)?;

        if splits_with_configs.is_empty() {
            return Err(ApiError::BadRequest(
                "Transaction has no splits to sync".to_string(),
            ));
        }

        let mut grouped = self.group_splits_by_provider(splits_with_configs);
        if grouped.is_empty() {
            return Err(ApiError::BadRequest(
                "No splits have a configured split provider".to_string(),
            ));
        }

        if let Some(provider_type) = only {
            let on_provider = self.provider_ids_of_type(&grouped, provider_type)?;
            grouped.retain(|provider_id, _| on_provider.contains(provider_id));
            if grouped.is_empty() {
                return Err(ApiError::BadRequest(format!(
                    "Transaction is not split with anyone on {provider_type}"
                )));
            }
        }

        // A provider the user keeps out of it stays out while another one is synced (#365).
        // When all of them are, only a sync asked for by hand sends them.
        if !by_hand || !grouped.values().all(|bucket| self.is_kept_here(bucket)) {
            grouped.retain(|_, bucket| !self.is_kept_here(bucket));
        }
        if grouped.is_empty() {
            return Ok(serde_json::json!({
                "status": "sync_skipped",
                "message": "Kept here, as chosen",
            }));
        }

        // Every provider bucket gets its own expense, so sync them all (#153).
        let mut results = Vec::with_capacity(grouped.len());
        for (provider_id, splits_group) in grouped {
            let result = self
                .sync_provider_bucket(&transaction, provider_id, splits_group, 0)
                .await;
            results.push((provider_id, result));
        }
        combine_provider_results(results)
    }

    fn provider_ids_of_type(
        &self,
        grouped: &BTreeMap<Uuid, Vec<(TransactionSplit, PersonSplitConfig)>>,
        provider_type: SplitProviderType,
    ) -> ApiResult<Vec<Uuid>> {
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        Ok(split_providers::table
            .filter(split_providers::id.eq_any(grouped.keys()))
            .filter(split_providers::provider_type.eq(provider_type))
            .select(split_providers::id)
            .load(&mut conn)?)
    }

    /// The `sync_transaction` flow for ONE provider's bucket of splits.
    ///
    /// `retry_count` is the attempt count written when this creates an expense or fails
    /// to: 0 for a fresh sync, the next attempt number for `retry_failed_sync`.
    async fn sync_provider_bucket(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits_group: Vec<(TransactionSplit, PersonSplitConfig)>,
        retry_count: i32,
    ) -> ApiResult<serde_json::Value> {
        let transaction = transaction.clone();

        // What the user or the client chose goes before anything found here (#365).
        if self.get_linked_expense_id(&splits_group).is_none()
            && let Some(review) =
                repositories::split_link_review::find(&self.pool, transaction.id, provider_id)?
        {
            return self
                .carry_out_choice(&transaction, provider_id, splits_group, review, retry_count)
                .await;
        }

        if let Some(expense) = self
            .accepted_expense(&transaction, provider_id, &splits_group)
            .await?
        {
            for (split, _) in &splits_group {
                self.upsert_sync_record(
                    split.id,
                    provider_id,
                    Some(expense.external_expense_id.clone()),
                    SyncStatus::Synced,
                    None,
                    0,
                );
            }
            return Ok(serde_json::json!({
                "status": "synced",
                "external_expense_id": expense.external_expense_id,
                "message": "Linked, with a difference you chose to leave",
            }));
        }

        // Refuse before any branch below can create, LINK or mark an expense in sync:
        // matching an expense against only the mapped splits would also report
        // "synced" for an expense that has no share for the unmapped person (#106).
        self.refuse_unmapped_splits(transaction.id, provider_id, &splits_group)?;

        // Check if this is a DEBT account transaction (paid by others)
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        let account = accounts::table
            .find(transaction.account_id)
            .first::<Account>(&mut conn)?;
        drop(conn);
        let is_debt = account.account_type == crate::types::AccountType::Debt;

        if let Some(expense_id) = self
            .adopt_unconfirmed_create(&transaction, provider_id, &splits_group, retry_count)
            .await?
        {
            if is_debt
                && let Ok(Some(expense)) = self.fetch_linked_expense(provider_id, &expense_id).await
            {
                let owner_id = self.get_payer_info(provider_id)?.0;
                self.update_debt_metadata_from_expense(transaction.id, &expense, &owner_id)
                    .await;
            }
            return Ok(serde_json::json!({
                "status": "linked",
                "external_expense_id": expense_id,
                "message": "The expense of an earlier sync was found, linked and updated",
            }));
        }

        if is_debt {
            // Debt transaction sync flow:
            // 1. Check if already linked to an external expense
            // 2. Search for matching expenses (where friend paid)
            // 3. If match found -> link it
            // 4. If no match -> create new expense with friend as payer

            let existing_expense_id = self.get_linked_expense_id(&splits_group);

            if let Some(ref ext_id) = existing_expense_id {
                // Already linked — fetch expense and compare with local data
                let linked_expense = self.fetch_linked_expense(provider_id, ext_id).await?;
                if let Some(ref expense) = linked_expense {
                    let payer_info = self.get_payer_info(provider_id)?;
                    let current_user_external_id = &payer_info.0;

                    let splits_match = self.compare_debt_splits(
                        &transaction,
                        account.currency,
                        &splits_group,
                        expense,
                        current_user_external_id,
                    );

                    if splits_match {
                        // In sync — update metadata from Splitwise (backfill)
                        self.update_debt_metadata_from_expense(
                            transaction.id,
                            expense,
                            current_user_external_id,
                        )
                        .await;

                        for (split, _config) in &splits_group {
                            self.upsert_sync_record(
                                split.id,
                                provider_id,
                                Some(ext_id.clone()),
                                SyncStatus::Synced,
                                None,
                                0,
                            );
                        }
                        return Ok(serde_json::json!({
                            "status": "synced",
                            "external_expense_id": ext_id,
                            "message": "Debt transaction is in sync with split provider",
                        }));
                    }

                    // Mismatch — build comparison response for push/pull choice
                    // Build local shares from expense_participants metadata
                    let local_shares = self.build_debt_local_shares(
                        &transaction,
                        current_user_external_id,
                        &payer_info.1,
                    );

                    let external_shares: Vec<serde_json::Value> = expense
                        .users
                        .iter()
                        .map(|u| {
                            serde_json::json!({
                                "external_user_id": u.external_user_id,
                                "first_name": u.first_name,
                                "last_name": u.last_name,
                                "paid_share": u.paid_share,
                                "owed_share": u.owed_share,
                            })
                        })
                        .collect();

                    // For debt transactions, local_total should be the total_cost from metadata
                    // (the full expense amount), not the transaction amount (user's share)
                    let local_total = self
                        .get_debt_total_cost(transaction.id)
                        .unwrap_or_else(|| transaction.amount.abs().to_string());
                    let external_total = expense.cost.clone();

                    let error_msg =
                        "Debt expense mismatch: local and Splitwise data differ".to_string();

                    // Record mismatch status
                    for (split, _config) in &splits_group {
                        self.upsert_sync_record(
                            split.id,
                            provider_id,
                            Some(ext_id.clone()),
                            SyncStatus::Failed,
                            Some(error_msg.clone()),
                            0,
                        );
                    }

                    return Ok(serde_json::json!({
                        "status": "mismatch",
                        "external_expense_id": ext_id,
                        "message": error_msg,
                        "local_total": local_total,
                        "external_total": external_total,
                        "totals_differ": local_total != external_total,
                        "local_splits": local_shares,
                        "external_expense": {
                            "description": expense.description,
                            "cost": expense.cost,
                            "currency_code": expense.currency_code,
                            "date": expense.date,
                            "users": external_shares,
                        },
                    }));
                }
                // Linked expense was deleted — fall through to search/create
            }

            // Search for matching expenses on Splitwise
            // For debt transactions, we search by the friend's external ID and date range
            let payer_info = self.get_payer_info(provider_id)?;
            let current_user_external_id = &payer_info.0;

            let matches = self
                .find_debt_split_match(&transaction, &splits_group, provider_id)
                .await
                .inspect_err(|e| {
                    self.record_sync_failure(&splits_group, provider_id, e, retry_count)
                })?;

            // Check each match: the friend should be the payer (paid_share > 0)
            // and the current user should owe the transaction amount
            for matched_expense in &matches {
                if self.compare_debt_splits(
                    &transaction,
                    account.currency,
                    &splits_group,
                    matched_expense,
                    current_user_external_id,
                ) {
                    // Exact match -> link it and update metadata
                    for (split, _config) in &splits_group {
                        self.upsert_sync_record(
                            split.id,
                            provider_id,
                            Some(matched_expense.external_expense_id.clone()),
                            SyncStatus::Synced,
                            None,
                            0,
                        );
                    }
                    // Update local metadata with full expense details
                    self.update_debt_metadata_from_expense(
                        transaction.id,
                        matched_expense,
                        current_user_external_id,
                    )
                    .await;

                    return Ok(serde_json::json!({
                        "status": "linked",
                        "external_expense_id": matched_expense.external_expense_id,
                        "message": "Existing Splitwise expense found and linked (friend as payer)",
                    }));
                }
            }

            // No match found -> create new expense with friend as payer
            self.sync_splits_group_with_retry_count(
                &transaction,
                provider_id,
                splits_group.clone(),
                retry_count,
            )
            .await?;

            // After creating, fetch the expense from Splitwise to get full details
            // and update local metadata
            let new_expense_id = self.get_linked_expense_id(&splits_group);
            if let Some(ref ext_id) = new_expense_id {
                if let Ok(Some(ref created_expense)) =
                    self.fetch_linked_expense(provider_id, ext_id).await
                {
                    self.update_debt_metadata_from_expense(
                        transaction.id,
                        created_expense,
                        current_user_external_id,
                    )
                    .await;
                }
            }

            return Ok(serde_json::json!({
                "status": "created",
                "message": "Debt expense created on split provider (friend as payer)",
            }));
        }

        // --- Normal (non-debt) transaction sync flow below ---

        // Fetch person names for display
        let person_ids: Vec<Uuid> = splits_group.iter().map(|(s, _)| s.person_id).collect();
        let person_names: HashMap<Uuid, String> = {
            use crate::models::person::Person;
            use crate::schema::people;
            let mut conn = self.pool.get().map_err(|e| {
                tracing::error!("Failed to get DB connection: {}", e);
                ApiError::Internal
            })?;
            let persons: Vec<Person> = people::table
                .filter(people::id.eq_any(&person_ids))
                .load(&mut conn)?;
            persons.into_iter().map(|p| (p.id, p.name)).collect()
        };

        // Get the payer's info (current user) from provider credentials
        let payer_info = self.get_payer_info(provider_id)?;
        let is_income = transaction.amount > BigDecimal::from(0);
        let local_total = Self::as_expense(&transaction, account.currency, &splits_group).cost();

        // Build local user shares for comparison/display (including payer)
        let mut local_shares: Vec<serde_json::Value> = Vec::new();

        if is_income {
            // Income transaction: friend paid me.
            // On Splitwise: friend has owed_share=0 (they paid), I owe what they paid.
            // Show local shares with the same perspective.
            local_shares.push(serde_json::json!({
                "external_user_id": payer_info.0,
                "person_name": payer_info.1,
                "owed_share": local_total.to_string(),
            }));

            for (split, config) in &splits_group {
                let name = person_names
                    .get(&split.person_id)
                    .cloned()
                    .unwrap_or_else(|| format!("User {}", config.external_user_id));
                local_shares.push(serde_json::json!({
                    "external_user_id": config.external_user_id,
                    "person_name": name,
                    "owed_share": "0",
                }));
            }
        } else {
            // Expense transaction: I paid, others owe me.
            let total_split_amount: BigDecimal =
                splits_group.iter().map(|(s, _)| s.amount.abs()).sum();
            let payer_share = transaction.amount.abs() - &total_split_amount;

            local_shares.push(serde_json::json!({
                "external_user_id": payer_info.0,
                "person_name": payer_info.1,
                "owed_share": payer_share.to_string(),
            }));

            for (split, config) in &splits_group {
                let name = person_names
                    .get(&split.person_id)
                    .cloned()
                    .unwrap_or_else(|| format!("User {}", config.external_user_id));
                local_shares.push(serde_json::json!({
                    "external_user_id": config.external_user_id,
                    "person_name": name,
                    "owed_share": split.amount.abs().to_string(),
                }));
            }
        }

        let agrees = |expense: &ExternalExpenseDetail| {
            Self::compare_splits(
                &transaction,
                account.currency,
                &splits_group,
                expense,
                &payer_info.0,
            )
        };

        // Step 1: Check if already linked to an external expense
        let existing_expense_id = self.get_linked_expense_id(&splits_group);

        if let Some(ref ext_id) = existing_expense_id {
            // Already linked — fetch that specific expense and compare
            let linked_expense = self.fetch_linked_expense(provider_id, ext_id).await?;

            if let Some(expense) = linked_expense {
                let splits_match = agrees(&expense);

                if splits_match {
                    // Already in sync — ensure sync records reflect this
                    for (split, _config) in &splits_group {
                        self.upsert_sync_record(
                            split.id,
                            provider_id,
                            Some(ext_id.clone()),
                            SyncStatus::Synced,
                            None,
                            0,
                        );
                    }

                    return Ok(serde_json::json!({
                        "status": "synced",
                        "external_expense_id": ext_id,
                        "message": "Transaction is already in sync with split provider",
                    }));
                }

                // Splits differ — return mismatch
                return self.build_mismatch_response(
                    &local_total,
                    &splits_group,
                    provider_id,
                    &expense,
                    &local_shares,
                );
            }
            // Linked expense not found on provider (deleted?) — fall through to search
        }

        // Step 2: Not linked yet — search for matching expenses
        let matches = self
            .find_split_match_on_provider(&transaction, provider_id, &splits_group)
            .await
            .inspect_err(|e| {
                self.record_sync_failure(&splits_group, provider_id, e, retry_count)
            })?;

        if matches.is_empty() {
            // No match found -> create new expense
            self.sync_splits_group_with_retry_count(
                &transaction,
                provider_id,
                splits_group,
                retry_count,
            )
            .await?;

            return Ok(serde_json::json!({
                "status": "created",
                "message": "New expense created on split provider",
            }));
        }

        // Step 3: Check each match for exact split alignment
        for matched_expense in &matches {
            let splits_match = agrees(matched_expense);

            if splits_match {
                // Exact match -> link it
                for (split, _config) in &splits_group {
                    self.upsert_sync_record(
                        split.id,
                        provider_id,
                        Some(matched_expense.external_expense_id.clone()),
                        SyncStatus::Synced,
                        None,
                        0,
                    );
                }

                return Ok(serde_json::json!({
                    "status": "linked",
                    "external_expense_id": matched_expense.external_expense_id,
                    "message": "Existing expense found and linked",
                }));
            }
        }

        // Step 4: Amount matches but splits differ -> mismatch
        let first_match = &matches[0];
        self.build_mismatch_response(
            &local_total,
            &splits_group,
            provider_id,
            first_match,
            &local_shares,
        )
    }

    /// Do what was chosen for one provider, and nothing else (#365).
    ///
    /// The review row goes when it is done. When it fails, the row stays with the reason,
    /// and the next sync of this provider tries the same choice again.
    async fn carry_out_choice(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits_group: Vec<(TransactionSplit, PersonSplitConfig)>,
        review: SplitLinkReview,
        retry_count: i32,
    ) -> ApiResult<serde_json::Value> {
        let Some(choice) = review.stated() else {
            return Ok(serde_json::json!({
                "status": NEEDS_REVIEW,
                "message": "Saved here. Pick what to do with it on the split provider",
            }));
        };
        let done = match &choice.action {
            SplitLinkAction::Link { expense_id } => self
                .link_chosen_expense(transaction, provider_id, &splits_group, expense_id)
                .await
                .inspect_err(|e| {
                    self.record_sync_failure(&splits_group, provider_id, e, retry_count)
                }),
            SplitLinkAction::Create => {
                self.create_chosen_expense(
                    transaction,
                    provider_id,
                    &splits_group,
                    &review,
                    retry_count,
                )
                .await
            }
            // Neither is ever stored as a choice to carry out.
            SplitLinkAction::Local | SplitLinkAction::Review => {
                return Ok(serde_json::json!({ "status": NEEDS_REVIEW }));
            }
        };
        match done {
            Ok(result) => {
                repositories::split_link_review::delete(&self.pool, transaction.id, provider_id)?;
                Ok(result)
            }
            Err(e) => {
                let detail = match &e {
                    ApiError::External(reason) => reason.clone(),
                    other => other.reason_or("Something went wrong on our side"),
                };
                repositories::split_link_review::mark_failed(&self.pool, review.id, &detail)?;
                Err(e)
            }
        }
    }

    /// Link the expense the user picked. Neither side is changed, whatever differs.
    async fn link_chosen_expense(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits_group: &[(TransactionSplit, PersonSplitConfig)],
        expense_id: &str,
    ) -> ApiResult<serde_json::Value> {
        self.refuse_unmapped_splits(transaction.id, provider_id, splits_group)?;
        let expense = self
            .fetch_linked_expense(provider_id, expense_id)
            .await?
            .ok_or_else(|| {
                ApiError::Conflict("The expense you picked was deleted there".to_string())
            })?;
        let owner_id = self.get_payer_info(provider_id)?.0;
        let is_on_it = |id: &str| expense.users.iter().any(|u| u.external_user_id == id);
        if !is_on_it(&owner_id)
            || !splits_group
                .iter()
                .any(|(_, config)| is_on_it(&config.external_user_id))
        {
            return Err(ApiError::Conflict(
                "The expense you picked is not shared with anybody in this split".to_string(),
            ));
        }

        let split_ids: Vec<Uuid> = splits_group.iter().map(|(split, _)| split.id).collect();
        let linked = SplitSyncRecordRepository::record_link(
            &self.pool,
            transaction.id,
            &split_ids,
            provider_id,
            expense_id,
        )
        .map_err(|e| match e {
            ApiError::Database(diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::UniqueViolation,
                _,
            )) => ApiError::Conflict(
                "The expense you picked is linked to another transaction".to_string(),
            ),
            other => other,
        })?;
        if !linked {
            return Err(ApiError::Conflict(
                "The split was removed while it was being linked".to_string(),
            ));
        }

        // Of something someone else paid, the expense also says who else is on it. Only
        // taken over when it says the same: nothing here changes because of a link.
        let account = {
            let mut conn = self.pool.get().map_err(|e| {
                tracing::error!("Failed to get DB connection: {}", e);
                ApiError::Internal
            })?;
            accounts::table
                .find(transaction.account_id)
                .first::<Account>(&mut conn)?
        };
        if account.account_type == AccountType::Debt
            && self.debt_agrees(
                transaction,
                account.currency,
                splits_group,
                &expense,
                &owner_id,
            )
        {
            self.update_debt_metadata_from_expense(transaction.id, &expense, &owner_id)
                .await;
        }
        // The link stands either way: without this, a drift check lists the difference.
        if let Err(e) =
            drift_ignore_service::accept(&self.pool, transaction, &expense, &owner_id).await
        {
            tracing::error!(
                "Failed to accept the difference between {} and expense {}: {}",
                transaction.id,
                expense_id,
                e
            );
        }
        Ok(serde_json::json!({
            "status": "linked",
            "external_expense_id": expense_id,
            "message": "Linked to the expense that was picked",
        }))
    }

    /// Add the new expense the user asked for.
    ///
    /// Trying again must not add a second one: what an earlier attempt may have left there
    /// is linked first (#261), and so is an expense that has come to say exactly the same.
    async fn create_chosen_expense(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits_group: &[(TransactionSplit, PersonSplitConfig)],
        review: &SplitLinkReview,
        retry_count: i32,
    ) -> ApiResult<serde_json::Value> {
        self.refuse_unmapped_splits(transaction.id, provider_id, splits_group)?;
        if review.attempted {
            let adopted = self
                .adopt_unconfirmed_create(transaction, provider_id, splits_group, retry_count)
                .await?;
            if let Some(expense_id) = adopted {
                return Ok(serde_json::json!({
                    "status": "linked",
                    "external_expense_id": expense_id,
                    "message": "The expense of an earlier attempt was found, linked and updated",
                }));
            }
            let same = self
                .same_expense_on(transaction, provider_id, splits_group)
                .await
                .inspect_err(|e| {
                    self.record_sync_failure(splits_group, provider_id, e, retry_count)
                })?;
            if let Some(expense_id) = same {
                return self
                    .link_chosen_expense(transaction, provider_id, splits_group, &expense_id)
                    .await;
            }
        }

        self.sync_splits_group_with_retry_count(
            transaction,
            provider_id,
            splits_group.to_vec(),
            retry_count,
        )
        .await?;
        let expense_id = self.get_linked_expense_id(splits_group);
        if let Some(id) = &expense_id {
            // Picked from a preview, so the form was the question already (#114).
            let was_shown = review.stated().is_some_and(|choice| choice.seen.is_some());
            if let Some(log) = self.rehearsal.as_ref().filter(|_| was_shown) {
                log.was_chosen(id);
            }
            if self.is_debt(transaction)?
                && let Ok(Some(expense)) = self.fetch_linked_expense(provider_id, id).await
            {
                let owner_id = self.get_payer_info(provider_id)?.0;
                self.update_debt_metadata_from_expense(transaction.id, &expense, &owner_id)
                    .await;
            }
        }
        Ok(serde_json::json!({
            "status": "created",
            "external_expense_id": expense_id,
            "message": "New expense created on split provider",
        }))
    }

    /// The linked expense, when the user leaves its difference as it is and neither side has
    /// changed since. `None` too when it can't be read: then the caller finds out why.
    async fn accepted_expense(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits_group: &[(TransactionSplit, PersonSplitConfig)],
    ) -> ApiResult<Option<ExternalExpenseDetail>> {
        let Some(expense_id) = self.get_linked_expense_id(splits_group) else {
            return Ok(None);
        };
        let ignored =
            repositories::ignored_drift::list_by_user(&self.pool, transaction.user_id).await?;
        if ignored.iter().all(|row| {
            row.transaction_id != Some(transaction.id)
                || row.external_expense_id.as_ref() != Some(&expense_id)
        }) {
            return Ok(None);
        }
        let Ok(Some(expense)) = self.fetch_linked_expense(provider_id, &expense_id).await else {
            return Ok(None);
        };
        let owner_id = self.get_payer_info(provider_id)?.0;
        let accepted =
            drift_ignore_service::is_accepted(&self.pool, transaction, &expense, &owner_id).await?;
        Ok(accepted.then_some(expense))
    }

    fn is_debt(&self, transaction: &Transaction) -> ApiResult<bool> {
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        let account_type = accounts::table
            .find(transaction.account_id)
            .select(accounts::type_)
            .first::<AccountType>(&mut conn)?;
        Ok(account_type == AccountType::Debt)
    }

    /// A free expense that says exactly what this transaction does.
    async fn same_expense_on(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits_group: &[(TransactionSplit, PersonSplitConfig)],
    ) -> ApiResult<Option<String>> {
        let owner_id = self.get_payer_info(provider_id)?.0;
        let account = {
            let mut conn = self.pool.get().map_err(|e| {
                tracing::error!("Failed to get DB connection: {}", e);
                ApiError::Internal
            })?;
            accounts::table
                .find(transaction.account_id)
                .first::<Account>(&mut conn)?
        };
        let is_debt = account.account_type == AccountType::Debt;
        let found = if is_debt {
            self.find_debt_split_match(transaction, splits_group, provider_id)
                .await?
        } else {
            self.find_split_match_on_provider(transaction, provider_id, splits_group)
                .await?
        };
        Ok(found
            .into_iter()
            .find(|expense| {
                if is_debt {
                    self.debt_agrees(
                        transaction,
                        account.currency,
                        splits_group,
                        expense,
                        &owner_id,
                    )
                } else {
                    Self::compare_splits(
                        transaction,
                        account.currency,
                        splits_group,
                        expense,
                        &owner_id,
                    )
                }
            })
            .map(|expense| expense.external_expense_id))
    }

    /// Sync on transaction update.
    ///
    /// First deletes any remote expense the edit released by removing its splits
    /// (#109), then pushes what is left:
    /// If already linked to an external expense -> pushes updated local splits to provider.
    /// If not linked -> runs regular sync logic (search, link, or create).
    ///
    /// The push still runs when a release fails; the release error is returned so the
    /// caller sees it, and the failed record keeps it visible.
    pub async fn sync_on_update(&self, transaction_id: Uuid) -> ApiResult<serde_json::Value> {
        self.with_transaction_lock(transaction_id, move |service| async move {
            let released = service.delete_released_expenses(transaction_id).await;
            let pushed = service.push_on_update(transaction_id).await;
            released.and(pushed)
        })
        .await
    }

    async fn push_on_update(&self, transaction_id: Uuid) -> ApiResult<serde_json::Value> {
        let (transaction, splits_with_configs) =
            self.fetch_transaction_and_splits(transaction_id).await?;
        Self::refuse_trashed(&transaction)?;

        if splits_with_configs.is_empty() {
            return Ok(serde_json::json!({
                "status": "no_splits",
                "message": "Transaction has no splits to sync",
            }));
        }

        // A transaction whose create deliberately did not push (one with
        // `skip_split_sync`, or an old Settle up row) is never pushed by an edit either: the edit
        // would create an expense nobody asked for (#92). Once it IS linked (the owner
        // synced it by hand), edits keep that expense up to date as usual.
        if self.is_kept_here(&splits_with_configs) {
            tracing::info!(
                "Not pushing transaction {} on update: its splits are marked sync-skipped \
                 and it has no linked expense",
                transaction_id
            );
            return Ok(serde_json::json!({
                "status": "sync_skipped",
                "message": "Transaction was recorded without syncing; edits do not push it",
            }));
        }

        let grouped = self.group_splits_by_provider(splits_with_configs);
        if grouped.is_empty() {
            return Ok(serde_json::json!({
                "status": "no_provider",
                "message": "No splits have a configured split provider",
            }));
        }

        // Each provider bucket is pushed on its own (#153): one provider's expense
        // being linked says nothing about the other's.
        let mut results = Vec::with_capacity(grouped.len());
        for (provider_id, splits_group) in grouped {
            let result = if self.get_linked_expense_id(&splits_group).is_some() {
                // Already linked -> push updated local splits to provider
                self.push_provider_bucket(&transaction, provider_id, splits_group)
                    .await
            } else if self.is_kept_here(&splits_group) {
                Ok(serde_json::json!({
                    "status": "sync_skipped",
                    "message": "Kept here for this provider; edits do not push it",
                }))
            } else {
                // Not linked -> run regular sync logic for this bucket
                self.sync_provider_bucket(&transaction, provider_id, splits_group, 0)
                    .await
            };
            results.push((provider_id, result));
        }
        combine_provider_results(results)
    }

    /// Overwrite one provider's linked expense with the local splits of its bucket.
    async fn push_provider_bucket(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits_group: Vec<(TransactionSplit, PersonSplitConfig)>,
    ) -> ApiResult<serde_json::Value> {
        // `update_splits_group` refuses an unmapped person first (#106).
        self.push_edit(transaction, provider_id, splits_group)
            .await?;
        Ok(serde_json::json!({
            "status": "pushed",
            "message": "Local splits pushed to split provider",
        }))
    }

    /// Update the linked expense after an edit. While the user leaves a difference as it is,
    /// the expense keeps its own figures, and only the title, date and notes are sent.
    async fn push_edit(
        &self,
        transaction: &Transaction,
        provider_id: Uuid,
        splits_group: Vec<(TransactionSplit, PersonSplitConfig)>,
    ) -> ApiResult<()> {
        let keep = self
            .accepted_expense(transaction, provider_id, &splits_group)
            .await?;
        self.update_splits_group_keeping(transaction, provider_id, splits_group, keep)
            .await
    }

    /// Whether any split of the transaction points at a live remote expense, on any
    /// provider, or may have left one there (#261). Errors reading the records count as linked, so a read failure never
    /// silently stops an expense that does exist from being updated.
    fn any_split_linked<C>(&self, splits: &[(TransactionSplit, C)]) -> bool {
        splits.iter().any(|(split, _)| {
            match SplitSyncRecordRepository::find_by_split_id(&self.pool, split.id) {
                Ok(records) => records.iter().any(|record| {
                    (record.external_expense_id.is_some() || record.create_unconfirmed)
                        && record.status() != SyncStatus::Deleted
                }),
                Err(_) => true,
            }
        })
    }

    /// Whether this split stays out of the provider on purpose, and nothing of it is there.
    fn is_kept_here<C>(&self, splits: &[(TransactionSplit, C)]) -> bool {
        splits.iter().all(|(split, _)| split.sync_skipped) && !self.any_split_linked(splits)
    }

    /// Get the linked external expense ID from existing sync records, if any.
    fn get_linked_expense_id(
        &self,
        splits_group: &[(TransactionSplit, PersonSplitConfig)],
    ) -> Option<String> {
        for (split, _config) in splits_group {
            if let Ok(records) = SplitSyncRecordRepository::find_by_split_id(&self.pool, split.id) {
                for record in records {
                    if record.status() == SyncStatus::Synced
                        || record.status() == SyncStatus::Failed
                    {
                        if let Some(ext_id) = record.external_expense_id {
                            return Some(ext_id);
                        }
                    }
                }
            }
        }
        None
    }

    /// Fetch a specific linked expense from the provider by its external ID.
    pub async fn fetch_linked_expense(
        &self,
        provider_id: Uuid,
        external_expense_id: &str,
    ) -> ApiResult<Option<ExternalExpenseDetail>> {
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        let provider_model = split_providers::table
            .find(provider_id)
            .first::<SplitProviderModel>(&mut conn)?;

        let provider = self
            .providers
            .get(&provider_model.provider_type)
            .ok_or_else(|| {
                ApiError::BadRequest(format!(
                    "Unknown provider type: {}",
                    provider_model.provider_type
                ))
            })?;

        let encrypted = provider_model
            .credentials
            .get("encrypted")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                ApiError::InternalWithMessage("Invalid credentials format".to_string())
            })?;

        let credentials = encryption::decrypt_credentials(encrypted).map_err(|e| {
            ApiError::InternalWithMessage(format!("Failed to decrypt credentials: {}", e))
        })?;

        // Fetch the specific expense by ID
        let expense = provider
            .get_expense_by_id(&credentials, external_expense_id)
            .await
            .map_err(|e| {
                ApiError::External(format!(
                    "Failed to fetch expense {}: {}",
                    external_expense_id, e
                ))
            })?;

        Ok(expense)
    }

    /// Build a mismatch JSON response and record mismatch status on sync records.
    fn build_mismatch_response(
        &self,
        local_total: &BigDecimal,
        splits_group: &[(TransactionSplit, PersonSplitConfig)],
        provider_id: Uuid,
        expense: &ExternalExpenseDetail,
        local_shares: &[serde_json::Value],
    ) -> ApiResult<serde_json::Value> {
        let external_shares: Vec<serde_json::Value> = expense
            .users
            .iter()
            .map(|u| {
                serde_json::json!({
                    "external_user_id": u.external_user_id,
                    "first_name": u.first_name,
                    "last_name": u.last_name,
                    "paid_share": u.paid_share,
                    "owed_share": u.owed_share,
                })
            })
            .collect();

        // Check if totals differ (numeric comparison to handle "124.00" vs "124.0")
        let external_total_bd = expense.cost.parse::<BigDecimal>().unwrap_or_default();
        let totals_differ = *local_total != external_total_bd;
        let local_total = local_total.to_string();
        let external_total = expense.cost.clone();

        let error_msg = if totals_differ {
            format!(
                "Total amount mismatch: local {} vs external {}",
                local_total, external_total
            )
        } else {
            "Split mismatch: per-user splits differ".to_string()
        };

        // Record mismatch status on sync records
        for (split, _config) in splits_group {
            self.upsert_sync_record(
                split.id,
                provider_id,
                Some(expense.external_expense_id.clone()),
                SyncStatus::Failed,
                Some(error_msg.clone()),
                0,
            );
        }

        Ok(serde_json::json!({
            "status": "mismatch",
            "external_expense_id": expense.external_expense_id,
            "message": error_msg,
            "local_total": local_total,
            "external_total": external_total,
            "totals_differ": totals_differ,
            "local_splits": local_shares,
            "external_expense": {
                "description": expense.description,
                "cost": expense.cost,
                "currency_code": expense.currency_code,
                "date": expense.date,
                "users": external_shares,
            },
        }))
    }

    /// Pick the provider bucket whose sync records point at `external_expense_id`.
    ///
    /// A mismatch response records its expense on its own bucket's splits, so the push
    /// or pull that resolves it lands on that provider rather than on whichever bucket
    /// came first (#153). A transaction with a single bucket keeps resolving against
    /// it, as before, even when no record names the expense yet.
    ///
    /// Expense ids are only unique per provider, so two buckets can both name the
    /// same id. Every bucket that does is returned; the caller decides what that
    /// means for its action.
    fn buckets_for_expense(
        &self,
        grouped: BTreeMap<Uuid, Vec<(TransactionSplit, PersonSplitConfig)>>,
        external_expense_id: &str,
    ) -> ApiResult<Vec<ProviderBucket>> {
        if grouped.is_empty() {
            return Err(ApiError::BadRequest(
                "No splits have a configured split provider".to_string(),
            ));
        }
        if grouped.len() == 1 {
            return Ok(grouped.into_iter().collect());
        }

        let owners: Vec<ProviderBucket> = grouped
            .into_iter()
            .filter(|(provider_id, splits)| {
                splits.iter().any(|(split, _)| {
                    SplitSyncRecordRepository::find_by_split_and_provider(
                        &self.pool,
                        split.id,
                        *provider_id,
                    )
                    .ok()
                    .flatten()
                    .and_then(|record| record.external_expense_id)
                    .as_deref()
                        == Some(external_expense_id)
                })
            })
            .collect();

        if owners.is_empty() {
            return Err(ApiError::BadRequest(format!(
                "Expense {} is not linked to this transaction on any of its split \
                 providers. Sync the transaction first.",
                external_expense_id
            )));
        }
        Ok(owners)
    }

    /// Resolve a split mismatch by pushing local data or pulling external data.
    ///
    /// # Arguments
    ///
    /// * `transaction_id` - The local transaction ID
    /// * `external_expense_id` - The external expense to resolve against
    /// * `action` - "push" to overwrite provider with local, "pull" to update local from provider
    ///
    /// # Returns
    ///
    /// JSON value with resolution status
    pub async fn resolve_mismatch(
        &self,
        transaction_id: Uuid,
        external_expense_id: &str,
        action: &str,
    ) -> ApiResult<serde_json::Value> {
        let external_expense_id = external_expense_id.to_string();
        let action = action.to_string();
        self.with_transaction_lock(transaction_id, move |service| async move {
            service
                .resolve_against_expense(transaction_id, &external_expense_id, &action)
                .await
        })
        .await
    }

    async fn resolve_against_expense(
        &self,
        transaction_id: Uuid,
        external_expense_id: &str,
        action: &str,
    ) -> ApiResult<serde_json::Value> {
        let (transaction, splits_with_configs) =
            self.fetch_transaction_and_splits(transaction_id).await?;
        Self::refuse_trashed(&transaction)?;
        let all_splits = amounts_by_split(splits_with_configs.iter().map(|(split, _)| split));

        let grouped = self.group_splits_by_provider(splits_with_configs);

        let mut buckets = self.buckets_for_expense(grouped, external_expense_id)?;
        if buckets.len() > 1 {
            // The id names an expense on more than one provider. A push overwrites
            // each with the local splits, which is what syncing them means anyway;
            // a pull has no way to tell which expense the caller meant.
            if action == "pull" {
                return Err(ApiError::Conflict(format!(
                    "Expense {} exists on more than one of this transaction's split \
                     providers, so it is not clear which one to pull from",
                    external_expense_id
                )));
            }
            if action == "push" {
                for (provider_id, splits_group) in buckets {
                    self.update_splits_group(&transaction, provider_id, splits_group)
                        .await?;
                }
                return Ok(serde_json::json!({
                    "status": "pushed",
                    "message": "Local splits pushed to split provider",
                }));
            }
        }
        let (provider_id, splits_group) = buckets.pop().expect("at least one bucket");

        // A pull would otherwise mark the expense synced while an unmapped person's
        // split is still missing from it (#106). A push refuses in
        // `update_splits_group` too; refusing here covers both actions.
        self.refuse_unmapped_splits(transaction_id, provider_id, &splits_group)?;

        match action {
            "push" => {
                // Update the external expense with local split data
                self.update_splits_group(&transaction, provider_id, splits_group)
                    .await?;

                Ok(serde_json::json!({
                    "status": "pushed",
                    "message": "Local splits pushed to split provider",
                }))
            }
            "pull" => {
                // A pull links this transaction's splits to `external_expense_id`, which
                // the caller names. One expense belongs to at most one transaction
                // (#126), so refuse before overwriting any local amounts rather than
                // pull another transaction's numbers in and then fail to link.
                let claimed_by_others =
                    SplitSyncRecordRepository::find_expense_ids_linked_to_other_transactions(
                        &self.pool,
                        transaction_id,
                        provider_id,
                    )?;
                if claimed_by_others.contains(external_expense_id) {
                    return Err(ApiError::Conflict(format!(
                        "Expense {} is already linked to another transaction",
                        external_expense_id
                    )));
                }

                let expense = self
                    .fetch_linked_expense(provider_id, external_expense_id)
                    .await?
                    .ok_or_else(|| {
                        ApiError::NotFound(format!(
                            "Expense {} no longer exists on the split provider",
                            external_expense_id
                        ))
                    })?;
                self.store_pulled_expense(
                    transaction,
                    all_splits,
                    provider_id,
                    splits_group,
                    expense,
                )
                .await?;

                Ok(serde_json::json!({
                    "status": "pulled",
                    "message": "Local data updated from split provider",
                }))
            }
            _ => Err(ApiError::BadRequest(format!(
                "Invalid action: {}. Must be 'push' or 'pull'",
                action
            ))),
        }
    }

    /// Give a transaction the figures of its expense and mark it synced (#339).
    ///
    /// The amount, the splits, the debt details and the sync records are written together
    /// or not at all. An expense the transaction can't represent is refused.
    ///
    /// `all_splits` are the splits as they were before the expense was read. An edit does
    /// not wait for the provider, so one made meanwhile is refused, not overwritten.
    async fn store_pulled_expense(
        &self,
        transaction: Transaction,
        all_splits: BTreeMap<Uuid, BigDecimal>,
        provider_id: Uuid,
        splits_group: Vec<(TransactionSplit, PersonSplitConfig)>,
        expense: ExternalExpenseDetail,
    ) -> ApiResult<()> {
        let (owner_external_id, _) = self.get_payer_info(provider_id)?;
        let refused = |reason: String| {
            ApiError::Validation(format!("This expense can't be pulled: {reason}"))
        };

        repositories::in_transaction(&self.pool, "pull_expense", move |conn| {
            let current = transactions::table
                .find(transaction.id)
                .for_update()
                .first::<Transaction>(conn)?;
            Self::refuse_trashed(&current)?;
            let stored =
                repositories::transaction::list_splits_for_transaction_conn(conn, transaction.id)?;
            if current.amount != transaction.amount
                || current.account_id != transaction.account_id
                || amounts_by_split(&stored) != all_splits
            {
                return Err(ApiError::Conflict(
                    "The transaction was edited during the pull, so nothing was changed. \
                     Try again."
                        .to_string(),
                ));
            }

            let account = accounts::table
                .find(transaction.account_id)
                .first::<Account>(conn)?;
            let debt = if account.account_type == crate::types::AccountType::Debt {
                use crate::schema::debt_transaction_metadata as metadata;
                let stored = metadata::table
                    .filter(metadata::transaction_id.eq(transaction.id))
                    .select((metadata::total_cost, metadata::expense_participants))
                    .first::<(BigDecimal, Option<serde_json::Value>)>(conn)
                    .optional()?;
                Some(DebtDetails::from_stored(stored))
            } else {
                None
            };
            let local = LocalExpense {
                amount: &transaction.amount,
                currency: account.currency,
                splits: splits_group
                    .iter()
                    .map(|(split, config)| (config.external_user_id.as_str(), &split.amount))
                    .collect(),
                debt: debt.as_ref(),
            };
            let unchanged = local.agrees_with(&expense, &owner_external_id);
            let figures = local
                .figures_from(&expense, &owner_external_id)
                .map_err(refused)?;

            // The rows this expense doesn't cover, shared on another provider, keep their
            // amounts, so the new total has to leave room for them.
            let mut splits_after = all_splits.clone();
            for ((split, _), amount) in splits_group.iter().zip(&figures.splits) {
                splits_after.insert(split.id, amount.clone());
            }
            let shares: Vec<BigDecimal> = splits_after.values().map(|s| s.abs()).collect();
            rules::check_split_sum(&shares, &figures.amount)?;
            let turned = (figures.amount > 0) != (transaction.amount > 0);
            if turned && splits_after.len() > splits_group.len() {
                return Err(refused(
                    "the money goes the other way in it, and the transaction is also \
                     shared with someone who isn't in it"
                        .to_string(),
                ));
            }

            if figures.amount != transaction.amount {
                // Nothing here says how the new amount divides between the categories (#348).
                if repositories::transaction_part::exist_conn(conn, transaction.id)? {
                    return Err(refused(format!(
                        "it changes the amount from {} to {}, and the transaction is divided \
                         between categories. Change the amount and its parts here first",
                        crate::utils::decimal::money_string(&transaction.amount),
                        crate::utils::decimal::money_string(&figures.amount)
                    )));
                }
                diesel::update(transactions::table.find(transaction.id))
                    .set(transactions::amount.eq(&figures.amount))
                    .execute(conn)?;
            }
            for ((split, _), amount) in splits_group.iter().zip(figures.splits) {
                if amount != split.amount {
                    repositories::transaction::update_split_amount_conn(conn, split.id, amount)?;
                }
            }
            if debt.is_some() && !unchanged {
                let details = DebtDetails::from_expense(&expense);
                repositories::debt_transaction_metadata::update_expense_details_conn(
                    conn,
                    transaction.id,
                    details.total_cost,
                    details
                        .participants
                        .and_then(|people| serde_json::to_value(people).ok()),
                )?;
            }
            for (split, _) in &splits_group {
                Self::link_imported_split(
                    conn,
                    split.id,
                    provider_id,
                    &expense.external_expense_id,
                )?;
            }
            Ok(())
        })
        .await
    }

    /// Whether an expense says the same as a transaction on a regular account, by the rule
    /// drift detection uses too ([`LocalExpense::agrees_with`]).
    fn compare_splits(
        transaction: &Transaction,
        currency: CurrencyCode,
        local_splits: &[(TransactionSplit, PersonSplitConfig)],
        external_expense: &ExternalExpenseDetail,
        owner_external_id: &str,
    ) -> bool {
        Self::as_expense(transaction, currency, local_splits)
            .agrees_with(external_expense, owner_external_id)
    }

    /// A transaction on a regular account as one provider's expense, with the splits of the
    /// people who are there.
    fn as_expense<'a>(
        transaction: &'a Transaction,
        currency: CurrencyCode,
        splits: &'a [(TransactionSplit, PersonSplitConfig)],
    ) -> LocalExpense<'a> {
        LocalExpense {
            amount: &transaction.amount,
            currency,
            splits: splits
                .iter()
                .map(|(split, config)| (config.external_user_id.as_str(), &split.amount))
                .collect(),
            debt: None,
        }
    }

    /// Get the payer's external user ID and display name from provider credentials.
    ///
    /// Returns `(external_user_id, display_name)` tuple.
    fn get_payer_info(&self, provider_id: Uuid) -> ApiResult<(String, String)> {
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        let provider_model = split_providers::table
            .find(provider_id)
            .first::<SplitProviderModel>(&mut conn)?;

        let encrypted = provider_model
            .credentials
            .get("encrypted")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                ApiError::InternalWithMessage("Invalid credentials format".to_string())
            })?;

        let credentials = encryption::decrypt_credentials(encrypted).map_err(|e| {
            ApiError::InternalWithMessage(format!("Failed to decrypt credentials: {}", e))
        })?;

        let external_id =
            extract_external_user_id(&credentials).unwrap_or_else(|| "unknown".to_string());

        // Try to get the user's name from credentials, fall back to "You"
        let name = credentials
            .get("splitwise_user_name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "You".to_string());

        Ok((external_id, name))
    }

    /// Sync an external Splitwise expense into the local system.
    ///
    /// This is the entry point for importing expenses from Splitwise. It handles
    /// both cases:
    /// - **Paid by others**: Creates a DEBT account transaction (the user owes money)
    /// - **Paid by user**: Creates a regular transaction on a non-debt account with
    ///   splits for each participant the user is owed by
    ///
    /// Also handles:
    /// - Idempotency — won't create duplicates if already linked
    /// - Zero-share filtering — skips participants with no owed amount
    ///
    /// # Arguments
    ///
    /// * `user_id` - The authenticated user's ID
    /// * `external_expense` - The Splitwise expense to import
    /// * `provider_id` - The split provider ID
    ///
    /// # Returns
    ///
    /// JSON value with `status` field: "imported", "already_linked", or "not_applicable"
    pub async fn sync_external_expense(
        &self,
        user_id: Uuid,
        external_expense: &ExternalExpenseDetail,
        provider_id: Uuid,
    ) -> ApiResult<serde_json::Value> {
        let payer_info = self.get_payer_info(provider_id)?;
        let current_user_external_id = &payer_info.0;

        // Idempotency check: see if this user already linked this external expense
        let existing_records = SplitSyncRecordRepository::find_by_external_expense_id(
            &self.pool,
            user_id,
            &external_expense.external_expense_id,
        )?;

        if !existing_records.is_empty() {
            return Ok(serde_json::json!({
                "status": "already_linked",
                "external_expense_id": external_expense.external_expense_id,
                "message": "This external expense is already linked to a local transaction",
            }));
        }

        // Check if this expense was paid by someone else
        let payer_external_id =
            self.find_external_payer_id(external_expense, current_user_external_id);

        match payer_external_id {
            Some(payer_ext_id) => {
                // Paid by someone else — create a DEBT transaction
                // Get the payer's name from the expense users list
                let payer_user = external_expense
                    .users
                    .iter()
                    .find(|u| u.external_user_id == payer_ext_id);
                let payer_first_name = payer_user
                    .map(|u| u.first_name.as_str())
                    .unwrap_or("Unknown");
                let payer_last_name = payer_user.map(|u| u.last_name.as_str()).unwrap_or("");

                let payer_first_name = payer_first_name.to_string();
                let payer_last_name = payer_last_name.to_string();

                // Find the current user's owed share from the expense
                let user_owed_share = external_expense
                    .users
                    .iter()
                    .find(|u| u.external_user_id == *current_user_external_id)
                    .and_then(|u| u.owed_share.parse::<BigDecimal>().ok())
                    .unwrap_or_else(|| BigDecimal::from(0));

                // The payer's person, the debt transaction, its metadata, split and
                // sync record are written in ONE DB transaction (#116). A failed
                // sync-record write used to be logged and dropped, leaving an unlinked
                // transaction that the next import duplicated.
                let expense = external_expense.clone();
                let payer = payer_ext_id.clone();
                let owed = user_owed_share.clone();
                let imported =
                    repositories::in_transaction(&self.pool, "import_external_debt", move |conn| {
                        let payer_person_id = Self::find_or_create_person_by_external_id(
                            conn,
                            user_id,
                            &payer,
                            &payer_first_name,
                            &payer_last_name,
                            provider_id,
                        )?;
                        if owed == BigDecimal::from(0) {
                            return Ok(None);
                        }
                        Self::create_debt_from_external_expense(
                            conn,
                            user_id,
                            &expense,
                            &payer,
                            payer_person_id,
                            &owed,
                            provider_id,
                        )
                        .map(Some)
                    })
                    .await?;

                let Some(transaction_id) = imported else {
                    return Ok(serde_json::json!({
                        "status": "not_applicable",
                        "message": "Current user has no share in this expense",
                    }));
                };

                Ok(serde_json::json!({
                    "status": "imported",
                    "transaction_id": transaction_id,
                    "external_expense_id": external_expense.external_expense_id,
                    "message": format!(
                        "Created debt transaction for {} (paid by Splitwise user {})",
                        user_owed_share,
                        payer_ext_id
                    ),
                }))
            }
            None => {
                // Current user paid — create a regular transaction with splits
                let transaction_id = self
                    .create_transaction_from_external_expense(
                        user_id,
                        external_expense,
                        current_user_external_id,
                        provider_id,
                    )
                    .await?;

                Ok(serde_json::json!({
                    "status": "imported",
                    "transaction_id": transaction_id,
                    "external_expense_id": external_expense.external_expense_id,
                    "message": format!(
                        "Created regular transaction for {} (paid by current user)",
                        external_expense.cost
                    ),
                }))
            }
        }
    }

    /// Find the payer in an external expense who is NOT the current user.
    ///
    /// Returns `Some(external_user_id)` if someone else paid (has paid_share > 0),
    /// or `None` if the current user paid.
    fn find_external_payer_id(
        &self,
        expense: &ExternalExpenseDetail,
        current_user_external_id: &str,
    ) -> Option<String> {
        expense
            .users
            .iter()
            .find(|u| {
                u.external_user_id != *current_user_external_id
                    && u.paid_share
                        .parse::<BigDecimal>()
                        .map(|p| p > BigDecimal::from(0))
                        .unwrap_or(false)
            })
            .map(|u| u.external_user_id.clone())
    }

    /// Look up a local person by their external user ID on a given provider.
    ///
    /// Uses the `person_split_configs` table to find the mapping.
    pub async fn find_person_by_external_id(
        &self,
        external_user_id: &str,
        provider_id: Uuid,
    ) -> ApiResult<Option<Uuid>> {
        let config = repositories::person_split_config::find_by_external_user_id(
            &self.pool,
            external_user_id,
            provider_id,
        )
        .await?;

        Ok(config.map(|c| c.person_id))
    }

    /// Look up a local person by their external user ID, or auto-create one if not found.
    ///
    /// When importing expenses from an external provider, participants may not yet have
    /// a local Person record. This method:
    /// 1. Tries `find_person_by_external_id()` first
    /// 2. If not found, creates a new `Person` with the external user's name
    /// 3. Creates a `PersonSplitConfig` linking the new person to the external user
    ///
    /// # Arguments
    ///
    /// * `user_id` - The authenticated user's ID (owner of the person record)
    /// * `external_user_id` - The external platform user ID
    /// * `first_name` - The external user's first name
    /// * `last_name` - The external user's last name
    /// * `provider_id` - The split provider ID
    ///
    /// # Returns
    ///
    /// The person_id (existing or newly created). Runs on the caller's connection so
    /// the person and its mapping are created together with the import that needs
    /// them, all or nothing (#116).
    fn find_or_create_person_by_external_id(
        conn: &mut diesel::PgConnection,
        user_id: Uuid,
        external_user_id: &str,
        first_name: &str,
        last_name: &str,
        provider_id: Uuid,
    ) -> ApiResult<Uuid> {
        // Try to find an existing person mapped to this external user
        if let Some(config) = repositories::person_split_config::find_by_external_user_id_conn(
            conn,
            external_user_id,
            provider_id,
        )? {
            return Ok(config.person_id);
        }

        // Not found — auto-create a Person and PersonSplitConfig
        let name = format!("{} {}", first_name, last_name).trim().to_string();
        let name = if name.is_empty() {
            format!("Splitwise User {}", external_user_id)
        } else {
            name
        };

        tracing::info!(
            "Auto-creating person '{}' for external user {} on provider {}",
            name,
            external_user_id,
            provider_id
        );

        let new_person = NewPerson {
            user_id,
            name,
            email: None,
            phone: None,
            notes: Some(format!(
                "Auto-created from Splitwise (external user ID: {})",
                external_user_id
            )),
        };

        let person = repositories::person::create_person_conn(conn, user_id, new_person)?;

        // Link the new person to the external user via PersonSplitConfig
        let new_config = NewPersonSplitConfig {
            person_id: person.id,
            split_provider_id: provider_id,
            external_user_id: external_user_id.to_string(),
        };

        repositories::person_split_config::upsert_config_conn(conn, new_config)?;

        tracing::info!(
            "Created person {} with split config for external user {}",
            person.id,
            external_user_id
        );

        Ok(person.id)
    }

    /// Create a DEBT account transaction from an external expense where someone else paid.
    ///
    /// This creates:
    /// 1. A DEBT account for the expense's currency (lazily created)
    /// 2. A transaction on the DEBT account (negative amount = expense)
    /// 3. `debt_transaction_metadata` linking to the payer person
    /// 4. A `transaction_split` for the payer (negative amount = I owe them)
    /// 5. A `split_sync_record` linking the split to the external expense
    ///
    /// # Returns
    ///
    /// The ID of the created transaction. Runs on the caller's connection: every row,
    /// the sync record included, is written in the caller's DB transaction (#116).
    fn create_debt_from_external_expense(
        conn: &mut diesel::PgConnection,
        user_id: Uuid,
        expense: &ExternalExpenseDetail,
        payer_external_id: &str,
        payer_person_id: Uuid,
        user_owed_share: &BigDecimal,
        provider_id: Uuid,
    ) -> ApiResult<Uuid> {
        // Parse currency from the expense
        let currency = CurrencyCode::from_code(&expense.currency_code).ok_or_else(|| {
            ApiError::BadRequest(format!(
                "Unsupported currency code: {}",
                expense.currency_code
            ))
        })?;

        // Get or create DEBT account for this currency
        let debt_account =
            repositories::account::get_or_create_debt_account_conn(conn, user_id, currency)?;

        // Parse the expense date
        let expense_date = chrono::DateTime::parse_from_rfc3339(&expense.date)
            .or_else(|_| {
                // Try parsing as just a date (YYYY-MM-DD)
                chrono::NaiveDate::parse_from_str(&expense.date, "%Y-%m-%d")
                    .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc().fixed_offset())
            })
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());

        // Amount is negative (expense paid by someone else)
        let amount = -user_owed_share.abs();

        // Create the transaction on the DEBT account
        let new_transaction = NewTransaction {
            user_id,
            account_id: debt_account.id,
            category_id: None, // User can categorize later
            title: expense.description.clone(),
            amount: amount.clone(),
            date: expense_date,
            notes: Some(format!(
                "Imported from Splitwise (expense #{})",
                expense.external_expense_id
            )),
            split_group_id: None,
        };

        let transaction =
            repositories::transaction::create_transaction_conn(conn, new_transaction)?;

        tracing::info!(
            "Created debt transaction {} from Splitwise expense {} for user {} (payer: {})",
            transaction.id,
            expense.external_expense_id,
            user_id,
            payer_external_id
        );

        // Build expense_participants JSONB from the external expense users
        let participants_json: Vec<serde_json::Value> = expense
            .users
            .iter()
            .map(|u| {
                serde_json::json!({
                    "name": format!("{} {}", u.first_name, u.last_name).trim(),
                    "external_user_id": u.external_user_id,
                    "paid_share": u.paid_share,
                    "owed_share": u.owed_share,
                })
            })
            .collect();

        // Parse total_cost from the expense
        let total_cost = expense
            .cost
            .parse::<BigDecimal>()
            .unwrap_or_else(|_| user_owed_share.abs());

        // Create debt_transaction_metadata with full expense details
        let new_metadata = NewDebtTransactionMetadata {
            transaction_id: transaction.id,
            payer_person_id,
            total_cost,
            expense_participants: Some(serde_json::Value::Array(participants_json)),
        };
        repositories::debt_transaction_metadata::create_metadata_conn(conn, new_metadata)?;

        // Create split for debt tracking (negative = I owe them)
        let new_split = NewTransactionSplit {
            transaction_id: transaction.id,
            person_id: payer_person_id,
            amount: amount.clone(),
            sync_skipped: false,
        };
        let split = repositories::transaction::create_split_conn(conn, new_split)?;

        // Create sync record linking the split to the external expense. A failure
        // rolls the whole import back instead of leaving an unlinked transaction.
        Self::link_imported_split(conn, split.id, provider_id, &expense.external_expense_id)?;

        Ok(transaction.id)
    }

    /// Create a regular (non-debt) transaction from an external expense where the
    /// current user paid.
    ///
    /// This creates:
    /// 1. A transaction on the user's default account for the expense currency, or else on
    ///    their newest active non-debt account in it
    /// 2. A `transaction_split` for each participant (excluding the current user)
    /// 3. A `split_sync_record` linking each split to the external expense
    ///
    /// # Returns
    ///
    /// The ID of the created transaction.
    async fn create_transaction_from_external_expense(
        &self,
        user_id: Uuid,
        expense: &ExternalExpenseDetail,
        current_user_external_id: &str,
        provider_id: Uuid,
    ) -> ApiResult<Uuid> {
        // Parse currency from the expense
        let currency = CurrencyCode::from_code(&expense.currency_code).ok_or_else(|| {
            ApiError::BadRequest(format!(
                "Unsupported currency code: {}",
                expense.currency_code
            ))
        })?;

        // The account the user chose for this currency (#42), else their newest non-debt
        // account in it. Never an archived one, which the pickers no longer show (#319).
        let preferred =
            preferences_service::default_account_for(&self.pool, user_id, currency).await?;
        let account = match preferred {
            Some(account) => account,
            None => repositories::account::list_visible_by_user(&self.pool, user_id, false)
                .await?
                .into_iter()
                .find(|a| a.currency == currency)
                .ok_or_else(|| {
                    ApiError::BadRequest(format!(
                        "No active account found for currency {}. \
                         Please create or unarchive an account with this currency first.",
                        currency.as_str()
                    ))
                })?,
        };

        // Parse the expense date
        let expense_date = chrono::DateTime::parse_from_rfc3339(&expense.date)
            .or_else(|_| {
                chrono::NaiveDate::parse_from_str(&expense.date, "%Y-%m-%d")
                    .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc().fixed_offset())
            })
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());

        // Parse the total cost — expenses are stored as negative amounts
        let total_cost = expense
            .cost
            .parse::<BigDecimal>()
            .map_err(|_| ApiError::BadRequest(format!("Invalid expense cost: {}", expense.cost)))?;
        let amount = -total_cost.abs();

        // Create the transaction on the user's regular account
        let new_transaction = NewTransaction {
            user_id,
            account_id: account.id,
            category_id: None,
            title: expense.description.clone(),
            amount: amount.clone(),
            date: expense_date,
            notes: Some(format!(
                "Imported from Splitwise (expense #{})",
                expense.external_expense_id
            )),
            split_group_id: None,
        };

        // The transaction, any auto-created people, the splits and their sync records
        // are written in ONE DB transaction (#116). A failed sync-record write used to
        // be logged and dropped, leaving an unlinked transaction (and people) behind.
        let expense = expense.clone();
        let current_user_external_id = current_user_external_id.to_string();
        repositories::in_transaction(
            &self.pool,
            "import_external_expense",
            move |conn| -> ApiResult<Uuid> {
                let transaction =
                    repositories::transaction::create_transaction_conn(conn, new_transaction)?;

                tracing::info!(
                    "Created regular transaction {} from Splitwise expense {} for user {} (paid by user)",
                    transaction.id,
                    expense.external_expense_id,
                    user_id,
                );

                // Create splits for each participant (excluding the current user)
                // and link each split via a sync record
                for user in &expense.users {
                    // Skip the current user (the payer) — they don't get a split
                    if user.external_user_id == current_user_external_id {
                        continue;
                    }

                    let owed_share = user
                        .owed_share
                        .parse::<BigDecimal>()
                        .unwrap_or_else(|_| BigDecimal::from(0));

                    // Skip participants with zero owed share
                    if owed_share == BigDecimal::from(0) {
                        continue;
                    }

                    // Find or auto-create the local person mapped to this external user
                    let person_id = Self::find_or_create_person_by_external_id(
                        conn,
                        user_id,
                        &user.external_user_id,
                        &user.first_name,
                        &user.last_name,
                        provider_id,
                    )?;

                    let new_split = NewTransactionSplit {
                        transaction_id: transaction.id,
                        person_id,
                        amount: rules::signed_share(&transaction.amount, &owed_share),
                        sync_skipped: false,
                    };

                    let split = repositories::transaction::create_split_conn(conn, new_split)?;

                    // Create sync record linking this split to the external expense
                    Self::link_imported_split(
                        conn,
                        split.id,
                        provider_id,
                        &expense.external_expense_id,
                    )?;
                }

                Ok(transaction.id)
            },
        )
        .await
    }

    /// Record that an imported or pulled split IS the external expense (status synced), on
    /// the caller's own connection, so a failure rolls all of it back (#116).
    fn link_imported_split(
        conn: &mut diesel::PgConnection,
        split_id: Uuid,
        provider_id: Uuid,
        external_expense_id: &str,
    ) -> ApiResult<()> {
        SplitSyncRecordRepository::upsert_for_split_and_provider_conn(
            conn,
            NewSplitSyncRecord {
                transaction_split_id: split_id,
                split_provider_id: provider_id,
                external_expense_id: Some(external_expense_id.to_string()),
                sync_status: SyncStatus::Synced.as_str().to_string(),
                last_sync_at: Some(Utc::now()),
                last_error: None,
                retry_count: 0,
            },
        )?;
        Ok(())
    }

    /// Check if an external expense was paid by someone other than the current user.
    ///
    /// Returns `true` if the expense has a user with `paid_share > 0` who is NOT
    /// the current Splitwise user.
    pub fn is_paid_by_others(
        &self,
        expense: &ExternalExpenseDetail,
        provider_id: Uuid,
    ) -> ApiResult<bool> {
        let payer_info = self.get_payer_info(provider_id)?;
        let current_user_external_id = &payer_info.0;

        Ok(self
            .find_external_payer_id(expense, current_user_external_id)
            .is_some())
    }

    /// Search for matching Splitwise expenses for a debt transaction.
    ///
    /// For debt transactions, we search by the friend's external user ID (the payer)
    /// and the transaction date range. We filter by expenses where the cost matches
    /// the user's owed share (the local transaction amount).
    async fn find_debt_split_match(
        &self,
        transaction: &Transaction,
        splits_group: &[(TransactionSplit, PersonSplitConfig)],
        provider_id: Uuid,
    ) -> ApiResult<Vec<ExternalExpenseDetail>> {
        // Fetch provider credentials
        let mut conn = self.pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        let provider_model = split_providers::table
            .find(provider_id)
            .first::<SplitProviderModel>(&mut conn)?;

        drop(conn);

        let provider = self
            .providers
            .get(&provider_model.provider_type)
            .ok_or_else(|| {
                ApiError::BadRequest(format!(
                    "Unknown provider type: {}",
                    provider_model.provider_type
                ))
            })?;

        let encrypted = provider_model
            .credentials
            .get("encrypted")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                ApiError::InternalWithMessage("Invalid credentials format".to_string())
            })?;

        let credentials = encryption::decrypt_credentials(encrypted).map_err(|e| {
            ApiError::InternalWithMessage(format!("Failed to decrypt credentials: {}", e))
        })?;

        // Get the friend's external ID (the payer in the split)
        let friend_id = splits_group
            .first()
            .map(|(_, config)| config.external_user_id.clone());

        // Drop candidates another transaction has already claimed (see the note in
        // `find_split_match`). This transaction's own linked expense stays eligible.
        let claimed_by_others =
            SplitSyncRecordRepository::find_expense_ids_linked_to_other_transactions(
                &self.pool,
                transaction.id,
                provider_id,
            )?;

        let mut all_matches: Vec<ExternalExpenseDetail> = Vec::new();

        match expenses_around(
            provider.as_ref(),
            &credentials,
            friend_id.as_deref(),
            transaction.date,
        )
        .await
        {
            Ok(expenses) => {
                // For debt transactions, we don't filter by total cost matching
                // because the Splitwise expense cost may be larger (e.g., EUR 100 total
                // where the user's share is EUR 40). Instead, we'll compare in
                // compare_debt_splits() which checks the user's owed_share.
                for expense in expenses {
                    if !claimed_by_others.contains(&expense.external_expense_id) {
                        all_matches.push(expense);
                    }
                }
            }
            Err(e) => return Err(expense_search_error(provider_id, &e)),
        }

        Ok(all_matches)
    }

    /// Whether an expense says the same as a debt transaction, by the rule drift detection
    /// uses too ([`LocalExpense::agrees_with`]).
    ///
    /// Without stored participants there is too little to tell two expenses apart, so the
    /// answer is no and the caller goes on to create or push (which stores them).
    fn compare_debt_splits(
        &self,
        transaction: &Transaction,
        currency: CurrencyCode,
        local_splits: &[(TransactionSplit, PersonSplitConfig)],
        external_expense: &ExternalExpenseDetail,
        owner_external_id: &str,
    ) -> bool {
        let Some(participants) = self.get_debt_participants(transaction.id) else {
            return false;
        };
        // Rows from before the total was stored hold 0: then there is no total to compare.
        let total_cost = self
            .get_debt_total_cost(transaction.id)
            .unwrap_or_else(|| external_expense.cost.clone())
            .parse()
            .unwrap_or_default();
        let debt = DebtDetails {
            total_cost,
            participants: Some(participants),
        };
        LocalExpense {
            amount: &transaction.amount,
            currency,
            splits: local_splits
                .iter()
                .map(|(split, config)| (config.external_user_id.as_str(), &split.amount))
                .collect(),
            debt: Some(&debt),
        }
        .agrees_with(external_expense, owner_external_id)
    }

    /// [`Self::compare_debt_splits`], or for a debt with only the user's own share stored,
    /// whether that is what the expense says between the two of them.
    fn debt_agrees(
        &self,
        transaction: &Transaction,
        currency: CurrencyCode,
        local_splits: &[(TransactionSplit, PersonSplitConfig)],
        external_expense: &ExternalExpenseDetail,
        owner_external_id: &str,
    ) -> bool {
        if self.get_debt_participants(transaction.id).is_some() {
            return self.compare_debt_splits(
                transaction,
                currency,
                local_splits,
                external_expense,
                owner_external_id,
            );
        }
        let debt = DebtDetails {
            total_cost: transaction.amount.abs(),
            participants: None,
        };
        LocalExpense {
            debt: Some(&debt),
            ..Self::as_expense(transaction, currency, local_splits)
        }
        .agrees_with(external_expense, owner_external_id)
    }

    /// Get expense_participants from debt metadata for a transaction.
    fn get_debt_participants(
        &self,
        transaction_id: Uuid,
    ) -> Option<Vec<crate::models::debt_transaction_metadata::ExpenseParticipantInput>> {
        let mut conn = self.pool.get().ok()?;
        use crate::schema::debt_transaction_metadata;

        let meta = debt_transaction_metadata::table
            .filter(debt_transaction_metadata::transaction_id.eq(transaction_id))
            .first::<crate::models::debt_transaction_metadata::DebtTransactionMetadata>(&mut conn)
            .ok()?;

        meta.expense_participants.and_then(|json| {
            serde_json::from_value::<
                Vec<crate::models::debt_transaction_metadata::ExpenseParticipantInput>,
            >(json)
            .ok()
        })
    }

    /// Update local debt_transaction_metadata, transaction amount, and split amount
    /// from a Splitwise expense — all within a single database transaction.
    ///
    /// This is called after a successful sync to:
    /// 1. Populate `total_cost` and `expense_participants` from the external expense data
    /// 2. Update the transaction amount to match the user's owed share from Splitwise
    /// 3. Update the split amount to match
    ///
    /// The user's share is found by `owner_external_id`, their own id on the provider: they
    /// can have paid a part themselves and be listed anywhere (#342). When they have no
    /// share in the expense, the amounts stay as they are.
    ///
    /// All updates are atomic — either all succeed or none are applied.
    async fn update_debt_metadata_from_expense(
        &self,
        transaction_id: Uuid,
        expense: &ExternalExpenseDetail,
        owner_external_id: &str,
    ) {
        // Build participants JSON from the expense users
        let participants_json: Vec<serde_json::Value> = expense
            .users
            .iter()
            .map(|u| {
                serde_json::json!({
                    "name": format!("{} {}", u.first_name, u.last_name).trim(),
                    "external_user_id": u.external_user_id,
                    "paid_share": u.paid_share,
                    "owed_share": u.owed_share,
                })
            })
            .collect();

        let total_cost = expense
            .cost
            .parse::<BigDecimal>()
            .unwrap_or_else(|_| BigDecimal::from(0));

        let user_owed_share: Option<BigDecimal> = expense
            .users
            .iter()
            .find(|u| u.external_user_id == owner_external_id)
            .and_then(|u| u.owed_share.parse::<BigDecimal>().ok())
            .filter(|owed| *owed > BigDecimal::from(0));

        let participants_value = serde_json::Value::Array(participants_json);
        let pool = self.pool.clone();

        // Run all updates in a single database transaction
        let result = tokio::task::spawn_blocking(move || {
            use diesel::Connection;

            let mut conn = pool.get().map_err(|e| {
                tracing::error!("Failed to get DB connection: {}", e);
                e.to_string()
            })?;

            conn.transaction::<_, diesel::result::Error, _>(|conn| {
                // A new amount can't be spread over the categories the transaction is divided
                // between (#348). Leave it all as it is: the next sync reports the difference.
                if let Some(ref owed) = user_owed_share {
                    let keeps_its_amount: bool = diesel::select(diesel::dsl::exists(
                        transactions::table
                            .inner_join(crate::schema::transaction_parts::table)
                            .filter(transactions::id.eq(transaction_id))
                            .filter(transactions::amount.ne(-owed.abs())),
                    ))
                    .get_result(conn)?;
                    if keeps_its_amount {
                        tracing::warn!(
                            "Debt transaction {} is divided between categories, so its amount \
                             was not changed to {}",
                            transaction_id,
                            owed
                        );
                        return Ok(());
                    }
                }

                // 1. Update debt_transaction_metadata
                diesel::update(crate::schema::debt_transaction_metadata::table.filter(
                    crate::schema::debt_transaction_metadata::transaction_id.eq(transaction_id),
                ))
                .set((
                    crate::schema::debt_transaction_metadata::total_cost.eq(&total_cost),
                    crate::schema::debt_transaction_metadata::expense_participants
                        .eq(&participants_value),
                ))
                .execute(conn)?;

                // 2. Update transaction amount if the user's owed share differs
                if let Some(ref owed) = user_owed_share {
                    let current_tx = transactions::table
                        .find(transaction_id)
                        .first::<Transaction>(conn)?;

                    if current_tx.amount.abs() != *owed {
                        let new_amount = -owed.abs();
                        tracing::info!(
                            "Updating debt transaction {} amount from {} to {} based on Splitwise",
                            transaction_id,
                            current_tx.amount,
                            new_amount
                        );

                        diesel::update(transactions::table.find(transaction_id))
                            .set(transactions::amount.eq(&new_amount))
                            .execute(conn)?;

                        // 3. Update split amount
                        diesel::update(
                            transaction_splits::table
                                .filter(transaction_splits::transaction_id.eq(transaction_id)),
                        )
                        .set(transaction_splits::amount.eq(&new_amount))
                        .execute(conn)?;
                    }
                }

                Ok(())
            })
            .map_err(|e| e.to_string())
        })
        .await;

        match result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                tracing::error!(
                    "Failed to update debt metadata/amount for transaction {}: {}",
                    transaction_id,
                    e
                );
            }
            Err(e) => {
                tracing::error!("Task join error updating debt metadata: {}", e);
            }
        }
    }

    /// Build local shares for a debt transaction mismatch response.
    ///
    /// Returns all participants from the `expense_participants` metadata.
    fn build_debt_local_shares(
        &self,
        transaction: &Transaction,
        _current_user_external_id: &str,
        _current_user_name: &str,
    ) -> Vec<serde_json::Value> {
        if let Ok(mut conn) = self.pool.get() {
            use crate::schema::debt_transaction_metadata;

            if let Ok(meta) = debt_transaction_metadata::table
                .filter(debt_transaction_metadata::transaction_id.eq(transaction.id))
                .first::<crate::models::debt_transaction_metadata::DebtTransactionMetadata>(
                    &mut conn,
                )
            {
                if let Some(ref participants_json) = meta.expense_participants {
                    if let Ok(participants) = serde_json::from_value::<
                        Vec<crate::models::debt_transaction_metadata::ExpenseParticipantInput>,
                    >(participants_json.clone())
                    {
                        return participants
                            .iter()
                            .map(|p| {
                                serde_json::json!({
                                    "external_user_id": p.external_user_id.as_deref().unwrap_or(""),
                                    "person_name": p.name,
                                    "owed_share": p.owed_share,
                                    "paid_share": p.paid_share,
                                })
                            })
                            .collect();
                    }
                }
            }
        }

        // No participants available — return empty (shouldn't happen after first sync)
        vec![]
    }

    /// Get the total_cost from debt_transaction_metadata for a transaction.
    /// Returns the formatted total cost string, or None if not available.
    fn get_debt_total_cost(&self, transaction_id: Uuid) -> Option<String> {
        let mut conn = self.pool.get().ok()?;
        use crate::schema::debt_transaction_metadata;

        let meta = debt_transaction_metadata::table
            .filter(debt_transaction_metadata::transaction_id.eq(transaction_id))
            .first::<crate::models::debt_transaction_metadata::DebtTransactionMetadata>(&mut conn)
            .ok()?;

        let cost = meta.total_cost;
        if cost > BigDecimal::from(0) {
            Some(format!("{:.2}", cost))
        } else {
            None
        }
    }
}

/// Each split's amount by its id, to tell whether an edit changed them.
fn amounts_by_split<'a>(
    splits: impl IntoIterator<Item = &'a TransactionSplit>,
) -> BTreeMap<Uuid, BigDecimal> {
    splits
        .into_iter()
        .map(|split| (split.id, split.amount.clone()))
        .collect()
}

/// Group a transaction's sync records by the remote expense they point at, keeping
/// only those `keep` accepts. Records with no `external_expense_id` point at nothing
/// remote and are skipped. Keyed `(provider, expense)` in a `BTreeMap`, so each
/// remote expense is acted on exactly once and in a stable order, however many split
/// records share it.
fn records_by_expense(
    records: &[SplitSyncRecord],
    keep: impl Fn(&SplitSyncRecord) -> bool,
) -> std::collections::BTreeMap<(Uuid, String), Vec<Uuid>> {
    let mut grouped: std::collections::BTreeMap<(Uuid, String), Vec<Uuid>> =
        std::collections::BTreeMap::new();
    for record in records.iter().filter(|r| keep(r)) {
        if let Some(expense_id) = &record.external_expense_id {
            grouped
                .entry((record.split_provider_id, expense_id.clone()))
                .or_default()
                .push(record.id);
        }
    }
    grouped
}

/// What the provider holds for a create that got no answer (#240).
enum UnconfirmedCreate {
    /// The one expense that has everything the create sent.
    Found(String),
    NotThere,
    /// It cannot be told whether an expense there is ours. Carries the reason to show.
    Unsure(String),
}

/// The provider's expenses with the currency and total a create sent, best match first.
#[derive(Default)]
struct CreateCandidates {
    /// Same title, exact time and shares: everything the create sent.
    same: Vec<ExternalExpenseDetail>,
    /// Same shares, other title or time.
    same_shares: Vec<ExternalExpenseDetail>,
    /// Same title, other shares.
    same_title: Vec<ExternalExpenseDetail>,
}

/// What the create without an answer sent, when the record has it.
fn sent_create(record: &SplitSyncRecord) -> Option<CreateExternalExpense> {
    let request = record.unconfirmed_create.clone()?;
    serde_json::from_value(request)
        .inspect_err(|e| {
            tracing::error!("Sync record {} has an unreadable create: {}", record.id, e);
        })
        .ok()
}

/// An expense as a sync error names it.
fn describe_expense(expense: &ExternalExpenseDetail) -> String {
    format!(
        "\"{}\", {} {}, dated {}",
        expense.description,
        expense.cost,
        expense.currency_code,
        expense.date.get(..10).unwrap_or(&expense.date)
    )
}

/// `(user, paid, owed)` rows as numbers by user, without people who neither paid nor
/// owe: a provider may leave those out. `None` when a share is not a number.
pub(crate) fn shares_by_user<'a>(
    rows: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
) -> Option<BTreeMap<&'a str, (BigDecimal, BigDecimal)>> {
    let zero = BigDecimal::from(0);
    let mut shares = BTreeMap::new();
    for (user, paid, owed) in rows {
        let paid = paid.parse::<BigDecimal>().ok()?;
        let owed = owed.parse::<BigDecimal>().ok()?;
        if paid != zero || owed != zero {
            shares.insert(user, (paid, owed));
        }
    }
    Some(shares)
}

/// Fold the per-provider results of one sync or push into the single response its
/// callers read (#153).
///
/// One bucket returns its result untouched, so a single-provider response is exactly
/// what it was. With more than one, every bucket has already been attempted by the
/// time this runs. An error from any of them is returned (the failing bucket has
/// written its failed records). Otherwise the top level is the result that most needs
/// the owner, a mismatch first so the mismatch dialog and bulk push see it, and
/// `providers` lists every bucket's result tagged with its `split_provider_id`.
fn combine_provider_results(
    results: Vec<(Uuid, ApiResult<serde_json::Value>)>,
) -> ApiResult<serde_json::Value> {
    if results.len() == 1 {
        let (_, result) = results.into_iter().next().expect("one result");
        return result;
    }

    let mut providers: Vec<serde_json::Value> = Vec::with_capacity(results.len());
    let mut first_error = None;
    for (provider_id, result) in results {
        match result {
            Ok(mut value) => {
                if let Some(object) = value.as_object_mut() {
                    object.insert(
                        "split_provider_id".to_string(),
                        serde_json::json!(provider_id),
                    );
                }
                providers.push(value);
            }
            Err(e) => {
                tracing::warn!("Split sync with provider {} failed: {}", provider_id, e);
                first_error.get_or_insert(e);
            }
        }
    }
    if let Some(e) = first_error {
        return Err(e);
    }

    let urgency = |value: &serde_json::Value| match value["status"].as_str() {
        Some("mismatch") => 0,
        Some("created") => 1,
        Some("pushed") => 2,
        Some("linked") => 3,
        _ => 4,
    };
    let mut top = providers
        .iter()
        .min_by_key(|value| urgency(value))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(object) = top.as_object_mut() {
        object.remove("split_provider_id");
        object.insert("providers".to_string(), serde_json::Value::Array(providers));
    }
    Ok(top)
}

/// Every expense with a friend dated within 3 days of `date`, each once.
async fn expenses_around(
    provider: &dyn SplitProvider,
    credentials: &serde_json::Value,
    friend_id: Option<&str>,
    date: chrono::DateTime<Utc>,
) -> Result<Vec<ExternalExpenseDetail>, SplitProviderError> {
    let day = date.date_naive();
    let window = chrono::Duration::days(3);
    expenses_between(provider, credentials, friend_id, day - window, day + window).await
}

/// Every expense with a friend dated from `first` to `last`, both included, each once.
///
/// It reads on to the last page: an expense left unread is one the sync creates again (#403).
pub(crate) async fn expenses_between(
    provider: &dyn SplitProvider,
    credentials: &serde_json::Value,
    friend_id: Option<&str>,
    first: chrono::NaiveDate,
    last: chrono::NaiveDate,
) -> Result<Vec<ExternalExpenseDetail>, SplitProviderError> {
    let dated_after = first.format("%Y-%m-%dT00:00:00Z").to_string();
    let dated_before = last.format("%Y-%m-%dT23:59:59Z").to_string();

    let mut expenses: Vec<ExternalExpenseDetail> = Vec::new();
    let mut found_ids: HashSet<String> = HashSet::new();
    let mut listed_ids: HashSet<String> = HashSet::new();
    let mut offset = 0;
    loop {
        let page = provider
            .get_expenses(
                credentials,
                friend_id,
                Some(&dated_after),
                Some(&dated_before),
                Some(SEARCH_PAGE_SIZE),
                Some(offset),
            )
            .await?;

        // A page with nothing new on it ends the list, so a provider that ignores the
        // offset cannot keep this going.
        let listed_before = listed_ids.len();
        listed_ids.extend(page.listed_ids);
        let nothing_new = listed_ids.len() == listed_before;

        for expense in page.expenses {
            if found_ids.insert(expense.external_expense_id.clone()) {
                expenses.push(expense);
            }
        }

        match page.next_offset {
            Some(next_offset) if !nothing_new => offset = next_offset,
            _ => return Ok(expenses),
        }
    }
}

/// The error for a provider that could not be searched for an existing expense.
fn expense_search_error(provider_id: Uuid, error: &impl std::fmt::Display) -> ApiError {
    tracing::error!(
        "Failed to search expenses from provider {}: {}",
        provider_id,
        error
    );
    ApiError::External(format!(
        "Could not check for an existing expense, so none was created: {}",
        error
    ))
}

/// The provider's user list for a "paid by others" expense, from its stored participants.
///
/// Splitwise needs the paid shares to add up to the cost. A single payer paid the whole
/// bill, so they get the full cost even when the stored share is stale. With several
/// payers each stored share is sent as it is (#252).
pub(crate) fn expense_users_from_participants(
    participants: &[ExpenseParticipantInput],
    cost: &str,
) -> Vec<ExpenseUser> {
    let is_payer =
        |p: &ExpenseParticipantInput| p.paid_share.trim().parse::<f64>().unwrap_or(0.0) > 0.0;
    let single_payer = participants.iter().filter(|p| is_payer(p)).count() == 1;

    participants
        .iter()
        .map(|p| ExpenseUser {
            external_user_id: p.external_user_id.clone().unwrap_or_default(),
            paid_share: if !is_payer(p) {
                "0.00".to_string()
            } else if single_payer {
                cost.to_string()
            } else {
                p.paid_share.trim().to_string()
            },
            owed_share: p.owed_share.clone(),
        })
        .collect()
}

/// Extract the external user ID from provider credentials.
/// Supports both Splitwise (`splitwise_user_id`) and SplitPro (`splitpro_user_id`).
pub(crate) fn extract_external_user_id(credentials: &serde_json::Value) -> Option<String> {
    // Try splitwise_user_id first, then splitpro_user_id
    credentials
        .get("splitwise_user_id")
        .or_else(|| credentials.get("splitpro_user_id"))
        .and_then(|v| {
            v.as_i64()
                .map(|id| id.to_string())
                .or_else(|| v.as_str().map(|s| s.to_string()))
        })
}
