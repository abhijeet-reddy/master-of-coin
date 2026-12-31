//! Portfolio Sync Service
//!
//! Core service that performs portfolio value synchronization between investment
//! accounts and external brokerage providers. Called by the worker binary to
//! execute PORTFOLIO_SYNC jobs.
//!
//! This module uses free functions (not a struct) — the worker calls these directly
//! with `pool` and `providers` parameters.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use uuid::Uuid;

use crate::DbPool;
use crate::models::investment_provider::InvestmentProviderRecord;
use crate::models::portfolio_sync::{AccountSyncResult, PortfolioSyncReport, PortfolioSyncRequest};
use crate::models::transaction::NewTransaction;
use crate::repositories;
use crate::services::investment_provider::{
    InvestmentProvider, InvestmentProviderError, PortfolioSnapshot,
};
use crate::services::zerodha::{ReadOutcome, ZerodhaService};
use crate::types::InvestmentProviderType;
use crate::utils::encryption;

/// Maximum number of retry attempts for provider API calls
const MAX_RETRIES: u32 = 3;

/// Minimum delta (in account currency) to create an adjustment transaction.
/// Avoids creating transactions for negligible floating-point differences.
/// Minimum absolute delta (in account currency) worth an adjustment: 0.01.
fn adjustment_threshold() -> bigdecimal::BigDecimal {
    bigdecimal::BigDecimal::new(1.into(), 2)
}

/// Main entry point for portfolio sync.
///
/// Orchestrates the full sync flow:
/// 1. Parse input to get optional account_id filter
/// 2. Query active investment providers for the user
/// 3. For each provider: fetch portfolio value, compare with balance, create adjustment
/// 4. Return a PortfolioSyncReport
///
/// # Arguments
///
/// * `pool` - Database connection pool
/// * `providers` - Map of provider_type -> provider implementation
/// * `zerodha` - Reads the accounts that follow Zerodha, whose units are stored instead of a value
/// * `user_id` - The user to run portfolio sync for
/// * `input` - Optional JSON input with `account_id` filter
///
/// # Returns
///
/// Serialized `PortfolioSyncReport` as JSON, or an error message string
pub async fn execute_portfolio_sync(
    pool: &DbPool,
    providers: &HashMap<InvestmentProviderType, Arc<dyn InvestmentProvider>>,
    zerodha: &ZerodhaService,
    user_id: Uuid,
    input: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    // Parse input to get optional account_id filter
    let request: Option<PortfolioSyncRequest> = input
        .as_ref()
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|e| format!("Failed to parse portfolio sync input: {}", e))?;

    let account_id_filter = request.and_then(|r| r.account_id);

    tracing::info!(
        "Starting portfolio sync for user {} (account filter: {:?})",
        user_id,
        account_id_filter
    );

    // Query active investment providers for the user
    let investment_providers = if let Some(account_id) = account_id_filter {
        // Sync a specific account
        match repositories::investment_provider::find_by_account_id(pool, account_id)
            .await
            .map_err(|e| format!("Failed to query investment provider: {}", e))?
        {
            Some(provider) if provider.is_active && provider.user_id == user_id => vec![provider],
            Some(_) => {
                return Err(
                    "Investment provider not found or not active for this account".to_string(),
                );
            }
            None => {
                return Err(format!(
                    "No investment provider configured for account {}",
                    account_id
                ));
            }
        }
    } else {
        // Sync all active providers for the user
        repositories::investment_provider::list_active_by_user(pool, user_id)
            .await
            .map_err(|e| format!("Failed to query investment providers: {}", e))?
    };

    if investment_providers.is_empty() {
        tracing::info!("No active investment providers for user {}", user_id);
        let report = PortfolioSyncReport {
            synced_accounts: Vec::new(),
            total_synced: 0,
            total_failed: 0,
        };
        return serde_json::to_value(&report)
            .map_err(|e| format!("Failed to serialize report: {}", e));
    }

    tracing::info!(
        "Found {} active investment provider(s) to sync",
        investment_providers.len()
    );

    let mut results: Vec<AccountSyncResult> = Vec::new();
    let mut total_synced: i64 = 0;
    let mut total_failed: i64 = 0;

    for inv_provider in &investment_providers {
        // Archived accounts never sync: an explicit request fails, a sync-all skips them.
        match repositories::account::find_by_id(pool, inv_provider.account_id).await {
            Ok(account) if account.archived_at.is_some() => {
                if account_id_filter.is_some() {
                    return Err(format!("Account {} is archived", account.id));
                }
                tracing::info!("Skipping archived account {} in portfolio sync", account.id);
                continue;
            }
            _ => {}
        }

        let result = if inv_provider.provider_type == InvestmentProviderType::Zerodha {
            read_zerodha_account(pool, zerodha, inv_provider).await
        } else {
            sync_single_account(pool, providers, user_id, inv_provider).await
        };

        match result {
            Ok(sync_result) => {
                match sync_result.status.as_str() {
                    "failed" => total_failed += 1,
                    // The session ends every morning, so this is neither.
                    SIGN_IN_NEEDED => {}
                    _ => total_synced += 1,
                }
                results.push(sync_result);
            }
            Err(error_msg) => {
                tracing::error!(
                    "Failed to sync account {}: {}",
                    inv_provider.account_id,
                    error_msg
                );
                total_failed += 1;
                results.push(AccountSyncResult {
                    account_id: inv_provider.account_id,
                    account_name: "Unknown".to_string(),
                    provider_type: inv_provider.provider_type,
                    previous_balance: "0.00".to_string(),
                    new_value: "0.00".to_string(),
                    adjustment_amount: "0.00".to_string(),
                    adjustment_transaction_id: None,
                    status: "failed".to_string(),
                    error: Some(error_msg),
                });
            }
        }
    }

    let report = PortfolioSyncReport {
        synced_accounts: results,
        total_synced,
        total_failed,
    };

    tracing::info!(
        "Portfolio sync complete: {} synced, {} failed",
        total_synced,
        total_failed
    );

    serde_json::to_value(&report).map_err(|e| format!("Failed to serialize report: {}", e))
}

/// Status of an account whose provider wants the user to sign in first.
const SIGN_IN_NEEDED: &str = "sign_in_needed";

/// Read the units of an account that follows Zerodha, if the user signed in today. Nothing
/// is booked: the value follows from the units.
async fn read_zerodha_account(
    pool: &DbPool,
    zerodha: &ZerodhaService,
    inv_provider: &InvestmentProviderRecord,
) -> Result<AccountSyncResult, String> {
    let account_id = inv_provider.account_id;
    let account = repositories::account::find_by_id(pool, account_id)
        .await
        .map_err(|e| format!("Failed to find account: {}", e))?;
    let balance = || async {
        repositories::account::calculate_balance(pool, account_id)
            .await
            .map_err(|e| format!("Failed to calculate account balance: {}", e))
    };
    let before = balance().await?;
    let outcome = zerodha
        .read(inv_provider.user_id, Some(account_id))
        .await
        .map_err(|e| format!("Failed to store the units: {}", e))?
        .into_iter()
        .next()
        .map(|(_, outcome)| outcome)
        .ok_or_else(|| "The account is no longer connected".to_string())?;
    let after = balance().await?;
    let (status, error) = match outcome {
        ReadOutcome::Read if before == after => ("no_change", None),
        ReadOutcome::Read => ("synced", None),
        ReadOutcome::SignInNeeded => (SIGN_IN_NEEDED, None),
        ReadOutcome::Failed(problem) => ("failed", Some(problem)),
    };
    Ok(AccountSyncResult {
        account_id,
        account_name: account.name,
        provider_type: inv_provider.provider_type,
        previous_balance: format!("{:.2}", before),
        new_value: format!("{:.2}", after),
        adjustment_amount: "0.00".to_string(),
        adjustment_transaction_id: None,
        status: status.to_string(),
        error,
    })
}

/// Sync a single investment account with its provider.
///
/// 1. Decrypt credentials
/// 2. Get provider implementation
/// 3. Fetch portfolio value with retry
/// 4. Refuse if an older connection already feeds from the same brokerage account (#390)
/// 5. Compare with current balance
/// 6. Create adjustment transaction if needed
async fn sync_single_account(
    pool: &DbPool,
    providers: &HashMap<InvestmentProviderType, Arc<dyn InvestmentProvider>>,
    user_id: Uuid,
    inv_provider: &InvestmentProviderRecord,
) -> Result<AccountSyncResult, String> {
    // Get account info
    let account = repositories::account::find_by_id(pool, inv_provider.account_id)
        .await
        .map_err(|e| format!("Failed to find account: {}", e))?;

    let account_name = account.name.clone();

    let credentials = read_credentials(inv_provider)?;

    // Get provider implementation
    let provider = providers.get(&inv_provider.provider_type).ok_or_else(|| {
        format!(
            "No provider implementation for type: {}",
            inv_provider.provider_type
        )
    })?;

    // Calculate current account balance
    let current_balance = repositories::account::calculate_balance(pool, inv_provider.account_id)
        .await
        .map_err(|e| format!("Failed to calculate account balance: {}", e))?;

    let refused = |reason: String| {
        tracing::warn!(
            "Not syncing account {}: {}",
            inv_provider.account_id,
            reason
        );
        AccountSyncResult {
            account_id: inv_provider.account_id,
            account_name: account_name.clone(),
            provider_type: inv_provider.provider_type,
            previous_balance: format!("{:.2}", current_balance),
            new_value: format!("{:.2}", current_balance),
            adjustment_amount: "0.00".to_string(),
            adjustment_transaction_id: None,
            status: "failed".to_string(),
            error: Some(reason),
        }
    };

    // A connection already identified is checked before it spends a request: the brokerage
    // limits them per account.
    let known = inv_provider.external_account_ref.as_ref();
    if let Some(own) = known
        && let Some(reason) = shared_account(pool, provider.as_ref(), inv_provider, own).await
    {
        return Ok(refused(reason));
    }

    // Fetch portfolio value with retry logic
    let snapshot = fetch_with_retry(provider.as_ref(), &credentials)
        .await
        .map_err(|e| fetch_failure(&e))?;

    if known.is_none() {
        store_external_account(pool, inv_provider.id, &snapshot).await?;
        if let Some(own) = &snapshot.external_account_ref
            && let Some(reason) = shared_account(pool, provider.as_ref(), inv_provider, own).await
        {
            return Ok(refused(reason));
        }
    }

    // Compute delta
    let delta = &snapshot.stock_value - &current_balance;

    tracing::info!(
        "Account {} ({}): provider_value={}, current_balance={}, delta={}",
        inv_provider.account_id,
        account_name,
        snapshot.stock_value,
        current_balance,
        delta
    );

    // Create adjustment transaction if delta exceeds threshold
    let adjustment_transaction_id = if delta.abs() > adjustment_threshold() {
        let new_transaction = NewTransaction {
            user_id,
            account_id: inv_provider.account_id,
            category_id: None,
            title: "Portfolio Value Adjustment".to_string(),
            amount: delta.clone(),
            date: Utc::now(),
            notes: Some(format!(
                "Automated portfolio sync: stock value {} (invested {})",
                snapshot.stock_value, snapshot.invested_amount
            )),
            split_group_id: None,
        };

        let transaction =
            repositories::transaction::create_transaction(pool, user_id, new_transaction)
                .await
                .map_err(|e| format!("Failed to create adjustment transaction: {}", e))?;

        tracing::info!(
            "Created adjustment transaction {} for account {} (delta: {})",
            transaction.id,
            inv_provider.account_id,
            delta
        );

        Some(transaction.id)
    } else {
        tracing::info!(
            "No adjustment needed for account {} (delta {} below threshold)",
            inv_provider.account_id,
            delta
        );
        None
    };

    let status = if adjustment_transaction_id.is_some() {
        "synced"
    } else {
        "no_change"
    };

    Ok(AccountSyncResult {
        account_id: inv_provider.account_id,
        account_name,
        provider_type: inv_provider.provider_type,
        previous_balance: format!("{:.2}", current_balance),
        new_value: format!("{:.2}", snapshot.stock_value),
        adjustment_amount: format!("{:.2}", delta),
        adjustment_transaction_id,
        status: status.to_string(),
        error: None,
    })
}

fn read_credentials(inv_provider: &InvestmentProviderRecord) -> Result<serde_json::Value, String> {
    let encrypted = inv_provider
        .credentials
        .get("encrypted")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Invalid credentials format".to_string())?;

    encryption::decrypt_credentials(encrypted)
        .map_err(|e| format!("Failed to decrypt credentials: {}", e))
}

/// Keep the brokerage account a key turned out to belong to, for connections made before it
/// was stored on connect (#390).
async fn store_external_account(
    pool: &DbPool,
    connection_id: Uuid,
    snapshot: &PortfolioSnapshot,
) -> Result<(), String> {
    let Some(external_ref) = &snapshot.external_account_ref else {
        tracing::warn!("The brokerage gave no account number for connection {connection_id}");
        return Ok(());
    };
    repositories::investment_provider::set_external_account_ref(
        pool,
        connection_id,
        external_ref.clone(),
    )
    .await
    .map_err(|e| format!("Failed to store the brokerage account: {}", e))
}

/// Why this connection must not sync: an older one of the user's already feeds from
/// brokerage account `own`, or that could not be ruled out. `None` when it may sync.
///
/// An older connection that has never been identified is asked now: a sync of only the
/// newer account would otherwise write the shared value before the older one next syncs.
async fn shared_account(
    pool: &DbPool,
    provider: &dyn InvestmentProvider,
    inv_provider: &InvestmentProviderRecord,
    own: &str,
) -> Option<String> {
    let broker = inv_provider.provider_type.label();
    let older =
        match repositories::investment_provider::list_older_feeding(pool, inv_provider).await {
            Ok(older) => older,
            Err(e) => return Some(format!("Failed to query investment providers: {}", e)),
        };

    for (other, name) in older {
        let external_ref = match &other.external_account_ref {
            Some(external_ref) => Some(external_ref.clone()),
            None => match identify(pool, provider, &other).await {
                Ok(external_ref) => external_ref,
                Err(e) => {
                    return Some(format!(
                        "Couldn't check whether \"{name}\" uses the same {broker} account, so \
                         the balance here was not changed. {e}"
                    ));
                }
            },
        };
        if external_ref.as_deref() == Some(own) {
            return Some(format!(
                "\"{name}\" already syncs from this {broker} account, so the balance here was \
                 not changed. Disconnect this account and update its value by hand."
            ));
        }
    }
    None
}

/// Ask the brokerage which account an older connection belongs to, and store the answer.
///
/// `None` when its key no longer works: that connection cannot sync, and must not hold up
/// the others.
async fn identify(
    pool: &DbPool,
    provider: &dyn InvestmentProvider,
    other: &InvestmentProviderRecord,
) -> Result<Option<String>, String> {
    let credentials = match read_credentials(other) {
        Ok(credentials) => credentials,
        Err(e) => {
            tracing::warn!("Skipping connection {} in the check: {}", other.id, e);
            return Ok(None);
        }
    };
    match fetch_with_retry(provider, &credentials).await {
        Ok(snapshot) => {
            store_external_account(pool, other.id, &snapshot).await?;
            Ok(snapshot.external_account_ref)
        }
        Err(InvestmentProviderError::AuthenticationFailed(_)) => Ok(None),
        Err(e) => Err(fetch_failure(&e)),
    }
}

fn fetch_failure(e: &InvestmentProviderError) -> String {
    if e.is_retryable() {
        format!("All retry attempts exhausted: {}", e)
    } else {
        format!("Provider error: {}", e)
    }
}

/// Wraps a single `get_portfolio_value()` call with exponential backoff retry.
///
/// - Max retries: 3
/// - Backoff: 1s, 2s, 4s (exponential)
/// - Only retries on `InvestmentProviderError::is_retryable()` errors
/// - Non-retryable errors fail immediately
async fn fetch_with_retry(
    provider: &dyn InvestmentProvider,
    credentials: &serde_json::Value,
) -> Result<PortfolioSnapshot, InvestmentProviderError> {
    let mut attempt = 0;
    loop {
        if attempt > 0 {
            let backoff_secs = 1u64 << (attempt - 1);
            tracing::info!(
                "Retrying provider API call (attempt {}/{}) after {}s backoff",
                attempt,
                MAX_RETRIES,
                backoff_secs
            );
            tokio::time::sleep(std::time::Duration::from_secs(backoff_secs)).await;
        }

        match provider.get_portfolio_value(credentials).await {
            Ok(snapshot) => return Ok(snapshot),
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
                if attempt == MAX_RETRIES {
                    return Err(e);
                }
            }
        }
        attempt += 1;
    }
}
