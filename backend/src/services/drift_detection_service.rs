//! Drift Detection Service
//!
//! Core service that performs drift detection between local split transactions
//! and external split provider expenses. Called by the worker binary to execute
//! drift detection jobs.
//!
//! This module uses free functions (not a struct) — the worker calls these directly
//! with `pool` and `providers` parameters.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use uuid::Uuid;

use crate::DbPool;
use crate::errors::{ApiError, ApiResult};
use crate::models::Transaction;
use crate::models::debt_transaction_metadata::ExpenseParticipantInput;
use crate::models::drift_detection::{
    DriftReport, DriftSummary, DriftedItem, ExternalSplitInfo, LocalSplitInfo, LocalSplitRow,
    LocalTransactionGroup, MissingOnExternal, MissingOnLocal, OwnShare, UnmappedUser,
};
use crate::models::split_provider::SplitProvider as SplitProviderModel;
use crate::schema::{
    accounts, debt_transaction_metadata, payments, people, person_split_configs, split_providers,
    split_sync_records, transaction_splits, transactions,
};
use crate::services::split_comparison::{DebtDetails, LocalExpense};
use crate::services::split_provider::{
    ExpensePage, ExternalExpenseDetail, SplitProvider, SplitProviderError,
};
use crate::types::{AccountType, CurrencyCode, SplitProviderType};
use crate::utils::encryption;

/// Maximum number of retry attempts for provider API calls
const MAX_RETRIES: u32 = 3;

/// Main entry point for drift detection.
///
/// Orchestrates the full drift detection flow:
/// 1. Fetch local split transactions in date range
/// 2. Fetch all external expenses from each active provider
/// 3. Build external user mapping
/// 4. Classify everything into synced/drifted/missing
///
/// # Arguments
///
/// * `pool` - Database connection pool
/// * `providers` - Map of provider_type -> provider implementation
/// * `user_id` - The user to run drift detection for
/// * `start_date` - Start of date range (inclusive)
/// * `end_date` - End of date range (inclusive)
///
/// # Returns
///
/// A `DriftReport` with summary counts and detailed items
pub async fn detect_drift(
    pool: &DbPool,
    providers: &HashMap<SplitProviderType, Arc<dyn SplitProvider>>,
    user_id: Uuid,
    start_date: DateTime<Utc>,
    end_date: DateTime<Utc>,
) -> ApiResult<DriftReport> {
    tracing::info!(
        "Starting drift detection for user {} from {} to {}",
        user_id,
        start_date,
        end_date
    );

    // Step 1: Fetch local split transactions in date range
    let local_txns = fetch_local_split_transactions(pool, user_id, start_date, end_date)?;
    tracing::info!("Found {} local transactions with splits", local_txns.len());

    // Step 2: Fetch all external expenses from each active provider
    let (external_expenses, current_user_external_ids) =
        fetch_all_external_expenses(pool, providers, user_id, start_date, end_date).await?;
    tracing::info!(
        "Found {} external expenses (current user external IDs: {:?})",
        external_expenses.len(),
        current_user_external_ids
    );

    // Step 3: Build external user mapping (external_user_id -> person_name)
    let user_mapping = build_external_user_mapping(pool, user_id)?;
    tracing::info!(
        "Built external user mapping with {} entries",
        user_mapping.len()
    );

    // Step 4: Classify everything
    let report = classify(
        &local_txns,
        &external_expenses,
        &user_mapping,
        &current_user_external_ids,
    );

    tracing::info!(
        "Drift detection complete: {} synced, {} drifted, {} missing on external, {} missing on local",
        report.summary.synced,
        report.summary.drifted,
        report.summary.missing_on_external,
        report.summary.missing_on_local
    );

    Ok(report)
}

/// How one transaction and the expense it is linked to differ, as a drift check would list
/// it. `None` when they agree.
pub fn drift_of(
    pool: &DbPool,
    transaction: &Transaction,
    expense: &ExternalExpenseDetail,
    owner_id: &str,
) -> ApiResult<Option<DriftedItem>> {
    let same_moment = fetch_local_split_transactions(
        pool,
        transaction.user_id,
        transaction.date,
        transaction.date,
    )?;
    let only: Vec<LocalTransactionGroup> = same_moment
        .into_iter()
        .filter(|group| group.transaction_id == transaction.id)
        .collect();
    let report = classify(
        &only,
        std::slice::from_ref(expense),
        &HashMap::new(),
        &[owner_id.to_string()],
    );
    Ok(report.drifted.into_iter().next())
}

/// Fetch local split transactions in the given date range.
///
/// Performs a Diesel query joining:
/// `transactions` INNER JOIN `transaction_splits` INNER JOIN `people`
/// INNER JOIN `person_split_configs` LEFT JOIN `split_sync_records` (the record for the
/// person's own provider), with the account's currency and type, and what is stored about a "paid by others" expense
///
/// Results are grouped by transaction_id for the classification step, newest first like the
/// ledger, so two checks over the same data list their items in the same order.
#[allow(clippy::type_complexity)]
fn fetch_local_split_transactions(
    pool: &DbPool,
    user_id: Uuid,
    start_date: DateTime<Utc>,
    end_date: DateTime<Utc>,
) -> ApiResult<Vec<LocalTransactionGroup>> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    // Query: transactions + transaction_splits + people + person_split_configs + split_sync_records
    let rows: Vec<(
        Uuid,                                            // t.id
        String,                                          // t.title
        BigDecimal,                                      // t.amount
        DateTime<Utc>,                                   // t.date
        Uuid,                                            // ts.id (split_id)
        BigDecimal,                                      // ts.amount (split_amount)
        String,                                          // p.name
        String,                                          // psc.external_user_id
        SplitProviderType,                               // sp.provider_type
        Option<String>,                                  // ssr.external_expense_id
        Option<String>,                                  // ssr.sync_status
        CurrencyCode,                                    // a.currency
        AccountType,                                     // a.type
        Option<(BigDecimal, Option<serde_json::Value>)>, // dtm.total_cost, participants
        Option<Uuid>,                                    // set for a payment
    )> = transactions::table
        .inner_join(accounts::table.on(accounts::id.eq(transactions::account_id)))
        .inner_join(
            transaction_splits::table.on(transaction_splits::transaction_id.eq(transactions::id)),
        )
        .inner_join(people::table.on(people::id.eq(transaction_splits::person_id)))
        .inner_join(
            person_split_configs::table
                .on(person_split_configs::person_id.eq(transaction_splits::person_id)),
        )
        .inner_join(
            split_providers::table
                .on(split_providers::id.eq(person_split_configs::split_provider_id)),
        )
        .left_join(
            split_sync_records::table.on(split_sync_records::transaction_split_id
                .eq(transaction_splits::id.nullable())
                .and(split_sync_records::split_provider_id.eq(split_providers::id))),
        )
        .left_join(
            debt_transaction_metadata::table
                .on(debt_transaction_metadata::transaction_id.eq(transactions::id)),
        )
        .left_join(payments::table.on(payments::transaction_id.eq(transactions::id)))
        .filter(transactions::user_id.eq(user_id))
        .filter(transactions::is_deleted.eq(false))
        .filter(transactions::date.ge(start_date))
        .filter(transactions::date.le(end_date))
        .select((
            transactions::id,
            transactions::title,
            transactions::amount,
            transactions::date,
            transaction_splits::id,
            transaction_splits::amount,
            people::name,
            person_split_configs::external_user_id,
            split_providers::provider_type,
            split_sync_records::external_expense_id.nullable(),
            split_sync_records::sync_status.nullable(),
            accounts::currency,
            accounts::type_,
            (
                debt_transaction_metadata::total_cost,
                debt_transaction_metadata::expense_participants,
            )
                .nullable(),
            payments::transaction_id.nullable(),
        ))
        .order((
            transactions::date.desc(),
            transactions::id.desc(),
            transaction_splits::id,
        ))
        .load(&mut conn)?;

    // Group by transaction_id. The order of the query keeps the rows of one together.
    let mut groups: Vec<LocalTransactionGroup> = Vec::new();
    // Track which split_ids we've already added (to avoid duplicates from LEFT JOIN)
    let mut seen_splits: HashSet<(Uuid, Uuid)> = HashSet::new();

    for row in rows {
        let (
            txn_id,
            txn_title,
            txn_amount,
            txn_date,
            split_id,
            split_amount,
            person_name,
            external_user_id,
            provider_type,
            external_expense_id,
            sync_status,
            currency,
            account_type,
            debt_metadata,
            payment_id,
        ) = row;

        // Deduplicate: a split may appear multiple times if it has multiple sync records
        // or if person_split_configs has multiple entries. We take the first match.
        let key = (txn_id, split_id);
        if seen_splits.contains(&key) {
            continue;
        }
        seen_splits.insert(key);

        let split = LocalSplitRow {
            _split_id: split_id,
            person_name,
            split_amount,
            external_user_id,
            provider_type,
            external_expense_id,
            _sync_status: sync_status,
        };

        match groups.last_mut() {
            Some(group) if group.transaction_id == txn_id => group.splits.push(split),
            _ => groups.push(LocalTransactionGroup {
                transaction_id: txn_id,
                transaction_title: txn_title,
                transaction_amount: txn_amount,
                transaction_date: txn_date,
                currency,
                debt: (account_type == AccountType::Debt)
                    .then(|| DebtDetails::from_stored(debt_metadata)),
                is_payment: payment_id.is_some(),
                splits: vec![split],
            }),
        }
    }

    Ok(groups)
}

/// Fetch all external expenses from each active provider for the user.
///
/// For each active `split_provider`:
/// 1. Decrypt credentials
/// 2. Get provider implementation
/// 3. Read every page of `get_expenses(None, ...)`, each with retry logic
/// 4. Collect and deduplicate by external_expense_id, per provider
///
/// If ANY provider fails after retries, returns an error (job should be marked FAILED).
///
/// Also extracts the current user's external ID from provider credentials.
///
/// # Returns
///
/// Tuple of (deduplicated expenses, current user's external_user_id)
async fn fetch_all_external_expenses(
    pool: &DbPool,
    providers: &HashMap<SplitProviderType, Arc<dyn SplitProvider>>,
    user_id: Uuid,
    start_date: DateTime<Utc>,
    end_date: DateTime<Utc>,
) -> ApiResult<(Vec<ExternalExpenseDetail>, Vec<String>)> {
    // Query active split_providers for this user
    let active_providers = {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        split_providers::table
            .filter(split_providers::user_id.eq(user_id))
            .filter(split_providers::is_active.eq(true))
            .load::<SplitProviderModel>(&mut conn)?
    };

    if active_providers.is_empty() {
        tracing::info!("No active split providers for user {}", user_id);
        return Ok((Vec::new(), Vec::new()));
    }

    let mut all_expenses: Vec<ExternalExpenseDetail> = Vec::new();
    // Collect every provider-specific external ID for the current user so
    // `classify()` can match the payer across any provider.
    let mut current_user_external_ids: Vec<String> = Vec::new();

    let dated_after = start_date.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let dated_before = end_date.format("%Y-%m-%dT%H:%M:%SZ").to_string();

    for provider_model in &active_providers {
        // Get provider implementation
        let provider = providers
            .get(&provider_model.provider_type)
            .ok_or_else(|| {
                ApiError::InternalWithMessage(format!(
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

        // Extract the current user's external ID **for this provider**.
        // Each provider has its own user-ID namespace, so we must use the
        // provider-specific ID when filtering expenses below.
        let provider_ext_id: Option<String> = credentials
            .get("splitwise_user_id")
            .or_else(|| credentials.get("splitpro_user_id"))
            .and_then(|v| {
                v.as_i64()
                    .map(|id| id.to_string())
                    .or_else(|| v.as_str().map(|s| s.to_string()))
            });

        if let Some(ref id) = provider_ext_id {
            if !current_user_external_ids.contains(id) {
                current_user_external_ids.push(id.clone());
            }
        }

        let current_ext_id = provider_ext_id.unwrap_or_default();

        // Fetch expenses with retry and pagination
        let mut offset = 0u32;
        let limit = 200u32;
        let mut listed_ids: HashSet<String> = HashSet::new();
        // Ids are only unique per provider, so each has its own set.
        let mut seen_expense_ids: HashSet<String> = HashSet::new();

        loop {
            let page = fetch_with_retry(
                provider.as_ref(),
                &credentials,
                &dated_after,
                &dated_before,
                limit,
                offset,
            )
            .await
            .map_err(|e| {
                ApiError::External(format!(
                    "Provider '{}' failed after retries: {}",
                    provider_model.provider_type, e
                ))
            })?;

            // A page with nothing new on it ends the list, so a provider that ignores the
            // offset cannot keep this going.
            let listed_before = listed_ids.len();
            listed_ids.extend(page.listed_ids);
            let nothing_new = listed_ids.len() == listed_before;

            for expense in page.expenses {
                // Filter out expenses where current user has zero owed_share AND zero paid_share
                let user_relevant = expense.users.iter().any(|u| {
                    u.external_user_id == current_ext_id
                        && (u.owed_share.parse::<f64>().unwrap_or(0.0) != 0.0
                            || u.paid_share.parse::<f64>().unwrap_or(0.0) != 0.0)
                });

                if !user_relevant {
                    continue;
                }

                // Deduplicate by external_expense_id
                if seen_expense_ids.insert(expense.external_expense_id.clone()) {
                    all_expenses.push(expense);
                }
            }

            match page.next_offset {
                Some(next_offset) if !nothing_new => offset = next_offset,
                _ => break,
            }
        }
    }

    Ok((all_expenses, current_user_external_ids))
}

/// Wraps a single `get_expenses()` call with exponential backoff retry.
///
/// - Max retries: 3
/// - Backoff: 1s, 2s, 4s (exponential)
/// - Only retries on `SplitProviderError::is_retryable()` errors
/// - Non-retryable errors fail immediately
async fn fetch_with_retry(
    provider: &dyn SplitProvider,
    credentials: &serde_json::Value,
    dated_after: &str,
    dated_before: &str,
    limit: u32,
    offset: u32,
) -> Result<ExpensePage, SplitProviderError> {
    let mut last_error: Option<SplitProviderError> = None;

    for attempt in 0..=MAX_RETRIES {
        if attempt > 0 {
            // Exponential backoff: 1s, 2s, 4s
            let backoff_secs = 1u64 << (attempt - 1);
            tracing::info!(
                "Retrying provider API call (attempt {}/{}) after {}s backoff",
                attempt,
                MAX_RETRIES,
                backoff_secs
            );
            tokio::time::sleep(std::time::Duration::from_secs(backoff_secs)).await;
        }

        match provider
            .get_expenses(
                credentials,
                None, // No friend filter — fetch all expenses
                Some(dated_after),
                Some(dated_before),
                Some(limit),
                Some(offset),
            )
            .await
        {
            Ok(page) => return Ok(page),
            Err(e) => {
                if !e.is_retryable() {
                    tracing::error!("Non-retryable provider error on attempt {}: {}", attempt, e);
                    return Err(e);
                }
                tracing::warn!(
                    "Retryable provider error on attempt {}/{}: {}",
                    attempt,
                    MAX_RETRIES,
                    e
                );
                last_error = Some(e);
            }
        }
    }

    Err(last_error.unwrap_or_else(|| {
        SplitProviderError::ApiError("All retry attempts exhausted".to_string())
    }))
}

/// Build a mapping of external_user_id -> person_name.
///
/// Queries `person_split_configs` JOIN `people` for the given user.
fn build_external_user_mapping(pool: &DbPool, user_id: Uuid) -> ApiResult<HashMap<String, String>> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;

    let rows: Vec<(String, String)> = person_split_configs::table
        .inner_join(people::table.on(people::id.eq(person_split_configs::person_id)))
        .filter(people::user_id.eq(user_id))
        .select((person_split_configs::external_user_id, people::name))
        .load(&mut conn)?;

    Ok(rows.into_iter().collect())
}

/// Core classification logic.
///
/// Each provider holds its own expense for its own people, so a transaction split across
/// providers is compared once per provider (#340), and counted once per expense. For each:
/// - If it has a sync record with an external_expense_id AND that expense is in the
///   provider's external set → compare splits → **synced** or **drifted**
/// - If it has a sync record but the expense is NOT in the external set → **missing on external**
/// - If it has NO sync record → **missing on external**
///
/// For each external expense NOT matched by any sync record → **missing on local**. Expenses
/// are matched by provider and id, because two providers can use the same id.
///
/// Local items keep the order of `local_txns`; missing_on_local is sorted newest first.
///
/// For missing_on_local items: checks each user's external_user_id against the mapping
/// to populate `unmapped_users`, and names the one who is the user.
///
/// Builds and returns `DriftReport` with summary counts satisfying invariants:
/// - `total_local = synced + drifted + missing_on_external`
/// - `total_external = synced + drifted + missing_on_local`
///
/// Made `pub` for integration testing.
pub fn classify(
    local_txns: &[LocalTransactionGroup],
    external_expenses: &[ExternalExpenseDetail],
    user_mapping: &HashMap<String, String>,
    current_user_external_ids: &[String],
) -> DriftReport {
    let external_map: HashMap<ExpenseKey, &ExternalExpenseDetail> = external_expenses
        .iter()
        .map(|e| (expense_key(e), e))
        .collect();

    // Track which external expenses are matched by sync records
    let mut matched: HashSet<ExpenseKey> = HashSet::new();

    let mut synced_count: i64 = 0;
    let mut drifted_items: Vec<DriftedItem> = Vec::new();
    let mut missing_on_external: Vec<MissingOnExternal> = Vec::new();

    for txn in local_txns {
        let parts = per_provider(txn);
        let is_across_providers = parts.len() > 1;
        for (provider_type, txn) in parts {
            let linked_expense = txn
                .splits
                .iter()
                .find_map(|s| s.external_expense_id.as_deref())
                .and_then(|id| external_map.get(&(provider_type, id)));

            let Some(external_expense) = linked_expense else {
                // Never sent, or deleted on the provider
                missing_on_external.push(MissingOnExternal {
                    transaction_id: txn.transaction_id,
                    transaction_title: txn.transaction_title.clone(),
                    transaction_date: txn.transaction_date,
                    amount: format!("{:.2}", txn.transaction_amount),
                    splits: split_infos(&txn, ""),
                    provider_type: is_across_providers.then_some(provider_type),
                    ignored: false,
                });
                continue;
            };
            matched.insert(expense_key(external_expense));

            let owner_id = owner_on(external_expense, current_user_external_ids);
            if owner_id.is_some_and(|id| as_expense(&txn).agrees_with(external_expense, id)) {
                synced_count += 1;
                continue;
            }

            let external_splits: Vec<ExternalSplitInfo> = external_expense
                .users
                .iter()
                .map(|u| ExternalSplitInfo {
                    external_user_id: u.external_user_id.clone(),
                    first_name: u.first_name.clone(),
                    last_name: u.last_name.clone(),
                    owed_share: u.owed_share.clone(),
                    paid_share: u.paid_share.clone(),
                })
                .collect();

            drifted_items.push(DriftedItem {
                transaction_id: txn.transaction_id,
                transaction_title: txn.transaction_title.clone(),
                transaction_date: txn.transaction_date,
                local_amount: format!("{:.2}", txn.transaction_amount),
                local_total: {
                    // Named only when it can differ from the transaction's own amount.
                    let cost = as_expense(&txn).cost();
                    (txn.debt.is_some() || cost != txn.transaction_amount.abs())
                        .then(|| format!("{cost:.2}"))
                },
                local_currency: Some(txn.currency.as_str().to_string()),
                external_expense_id: external_expense.external_expense_id.clone(),
                external_description: external_expense.description.clone(),
                external_cost: external_expense.cost.clone(),
                external_currency: Some(external_expense.currency_code.clone()),
                external_date: external_expense.date.clone(),
                local_splits: known_shares(&txn, owner_id.unwrap_or_default()),
                own_share: owner_id.map(|id| own_share(&txn, id)),
                external_splits,
                provider_type,
                ignored: false,
            });
        }
    }

    // Find external expenses not matched by any sync record → missing on local
    let mut missing_on_local: Vec<MissingOnLocal> = Vec::new();

    for expense in external_expenses {
        if matched.contains(&expense_key(expense)) {
            continue;
        }

        let users: Vec<ExternalSplitInfo> = expense
            .users
            .iter()
            .map(|u| ExternalSplitInfo {
                external_user_id: u.external_user_id.clone(),
                first_name: u.first_name.clone(),
                last_name: u.last_name.clone(),
                owed_share: u.owed_share.clone(),
                paid_share: u.paid_share.clone(),
            })
            .collect();

        // Check for unmapped users (external users not in person_split_configs)
        let unmapped_users: Vec<UnmappedUser> = expense
            .users
            .iter()
            .filter(|u| {
                // Skip the current user — they don't need a mapping
                if current_user_external_ids
                    .iter()
                    .any(|id| id == &u.external_user_id)
                {
                    return false;
                }
                // Check if this external user has a local mapping
                !user_mapping.contains_key(&u.external_user_id)
            })
            .map(|u| UnmappedUser {
                external_user_id: u.external_user_id.clone(),
                first_name: u.first_name.clone(),
                last_name: u.last_name.clone(),
            })
            .collect();

        missing_on_local.push(MissingOnLocal {
            external_expense_id: expense.external_expense_id.clone(),
            description: expense.description.clone(),
            cost: expense.cost.clone(),
            currency_code: expense.currency_code.clone(),
            date: expense.date.clone(),
            users,
            own_external_user_id: owner_on(expense, current_user_external_ids).map(String::from),
            unmapped_users,
            provider_type: expense.provider_type.clone(),
            ignored: false,
        });
    }
    missing_on_local.sort_by_cached_key(newest_first);

    let drifted_count = drifted_items.len() as i64;
    let missing_ext_count = missing_on_external.len() as i64;
    let missing_local_count = missing_on_local.len() as i64;

    // Invariants:
    // total_local = synced + drifted + missing_on_external
    // total_external = synced + drifted + missing_on_local
    let total_local = synced_count + drifted_count + missing_ext_count;
    let total_external = synced_count + drifted_count + missing_local_count;

    DriftReport {
        summary: DriftSummary {
            total_local,
            total_external,
            synced: synced_count,
            drifted: drifted_count,
            missing_on_external: missing_ext_count,
            missing_on_local: missing_local_count,
            ignored: 0,
        },
        drifted: drifted_items,
        missing_on_external,
        missing_on_local,
    }
}

/// Names an expense: ids are only unique per provider.
type ExpenseKey<'a> = (SplitProviderType, &'a str);

fn expense_key(expense: &ExternalExpenseDetail) -> ExpenseKey<'_> {
    (expense.provider_type, &expense.external_expense_id)
}

/// A transaction as each provider should hold it: whole, with only the people who are there.
/// The others' shares are then part of the user's own, as they are in the expense a sync sends.
/// Of a repayment or a payment to them they are left out of it.
fn per_provider(txn: &LocalTransactionGroup) -> Vec<(SplitProviderType, LocalTransactionGroup)> {
    let mut splits: BTreeMap<SplitProviderType, Vec<LocalSplitRow>> = BTreeMap::new();
    for split in &txn.splits {
        splits
            .entry(split.provider_type)
            .or_default()
            .push(split.clone());
    }
    splits
        .into_iter()
        .map(|(provider, splits)| {
            let part = LocalTransactionGroup {
                splits,
                ..txn.clone()
            };
            (provider, part)
        })
        .collect()
}

/// Sorts expenses by date, newest first, then by provider and id. A date that cannot be read
/// goes last.
fn newest_first(item: &MissingOnLocal) -> (Reverse<Option<DateTime<Utc>>>, String, String) {
    let date = DateTime::parse_from_rfc3339(&item.date)
        .ok()
        .map(|date| date.with_timezone(&Utc));
    (
        Reverse(date),
        item.provider_type.to_string(),
        item.external_expense_id.clone(),
    )
}

/// A local transaction as an expense, for the rule the sync uses too.
fn as_expense(txn: &LocalTransactionGroup) -> LocalExpense<'_> {
    LocalExpense {
        amount: &txn.transaction_amount,
        currency: txn.currency,
        splits: txn
            .splits
            .iter()
            .map(|s| (s.external_user_id.as_str(), &s.split_amount))
            .collect(),
        debt: txn.debt.as_ref(),
        is_payment: txn.is_payment,
    }
}

/// The user's id on this expense. The ids are from every provider the user has, so it is
/// the one that takes part. `None` when none does: then the expense cannot match.
fn owner_on<'a>(expense: &ExternalExpenseDetail, owner_ids: &'a [String]) -> Option<&'a str> {
    owner_ids
        .iter()
        .find(|id| expense.users.iter().any(|u| u.external_user_id == **id))
        .map(String::as_str)
}

/// The user's own share of a drifted expense, in the provider's terms.
fn own_share(txn: &LocalTransactionGroup, owner_id: &str) -> OwnShare {
    let share = as_expense(txn).own_share(owner_id);
    OwnShare {
        external_user_id: share.external_user_id,
        owed_share: format!("{:.2}", share.owed),
        paid_share: format!("{:.2}", share.paid),
    }
}

/// What the people of a transaction's splits paid and owe, in the provider's terms.
fn split_infos(txn: &LocalTransactionGroup, owner_id: &str) -> Vec<LocalSplitInfo> {
    let shares = as_expense(txn).shares(owner_id);
    txn.splits
        .iter()
        .map(|split| {
            let share = shares
                .iter()
                .find(|s| s.external_user_id == split.external_user_id);
            let zero = BigDecimal::from(0);
            let (paid, owed) = share.map_or((&zero, &zero), |s| (&s.paid, &s.owed));
            LocalSplitInfo {
                person_name: split.person_name.clone(),
                external_user_id: split.external_user_id.clone(),
                owed_share: format!("{owed:.2}"),
                paid_share: Some(format!("{paid:.2}")),
            }
        })
        .collect()
}

/// Everyone MOC knows on a drifted expense: the people of the splits, then for a debt the
/// other participants, the user among them, because the difference can be in their shares.
fn known_shares(txn: &LocalTransactionGroup, owner_id: &str) -> Vec<LocalSplitInfo> {
    let mut infos = split_infos(txn, owner_id);
    let participants = txn.debt.as_ref().and_then(|d| d.participants.as_deref());
    let Some(participants) = participants else {
        return infos;
    };
    for share in as_expense(txn).shares(owner_id) {
        if infos
            .iter()
            .any(|i| i.external_user_id == share.external_user_id)
        {
            continue;
        }
        let id_of = |p: &ExpenseParticipantInput| match p.external_user_id.as_deref() {
            None | Some("") => owner_id.to_string(),
            Some(id) => id.to_string(),
        };
        let name = participants
            .iter()
            .find(|p| id_of(p) == share.external_user_id)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        infos.push(LocalSplitInfo {
            person_name: name,
            external_user_id: share.external_user_id,
            owed_share: format!("{:.2}", share.owed),
            paid_share: Some(format!("{:.2}", share.paid)),
        });
    }
    infos
}
