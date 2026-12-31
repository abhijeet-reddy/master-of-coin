//! Bank Sync Service
//!
//! Core service for bank provider operations: OAuth callback handling,
//! transaction syncing, balance fetching, and transaction importing.
//! Called by handlers (thin) and the worker binary.
//!
//! This module uses free functions (not a struct).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::Json;
use bigdecimal::BigDecimal;
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use crate::DbPool;
use crate::errors::{ApiError, ApiResult};
use crate::models::bank_provider::{
    BankBalanceResponse, BankPending, BankProviderRecord, ExternalBankAccountResponse, LedgerMatch,
    NewBankProvider, PendingPayment, PendingStatus,
};
use crate::models::bank_sync::{
    BankBalanceInfo, BankImportResult, BankSyncReport, BankSyncSummary, FetchedBankTransaction,
};
use crate::models::transaction::NewTransaction;
use crate::repositories;
use crate::repositories::bank_sync::{LinkedImportOutcome, LinkedImportRow, RowFailure};
use crate::repositories::transfer::ImportRow;
use crate::services::bank_comparison::{self, PendingAmount, PendingPayments};
use crate::services::bank_provider::{
    BankProvider, BankProviderError, BankProviders, BankTransaction,
};
use crate::services::import_service;
use crate::services::transaction_rules::SplitPlan;
use crate::types::BankProviderType;
use crate::utils::encryption;

/// Maximum number of retry attempts for provider API calls
const MAX_RETRIES: u32 = 3;

/// Default lookback period for transaction fetching (days)
const DEFAULT_LOOKBACK_DAYS: i64 = 30;

/// Overlap (days) before the last sync when catching up after a reconnect, so
/// transactions the bank booked late are fetched too. Rows already imported
/// are flagged as such in the report.
const BACKFILL_OVERLAP_DAYS: i64 = 3;

/// How long a connect or sync waits for the consent expiry, which is only a
/// reminder and must not hold either up.
const CONSENT_EXPIRY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// How long a balance or sync waits for the pending payments, which must not hold it up.
const PENDING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

// ─── OAuth & Connection ──────────────────────────────────────────────

/// The TrueLayer provider, or the configuration error the user sees without it.
fn truelayer(providers: &BankProviders) -> ApiResult<&dyn BankProvider> {
    providers
        .get(&BankProviderType::TrueLayer)
        .map(|provider| provider.as_ref())
        .ok_or_else(|| {
            ApiError::Configuration(
                "TrueLayer not configured: set TRUELAYER_CLIENT_ID and TRUELAYER_CLIENT_SECRET"
                    .to_string(),
            )
        })
}

/// Generate a TrueLayer OAuth authorization URL.
///
/// Generates a signed state embedding user_id + account_id,
/// and returns the auth URL + state. See [`auth_url_for`].
pub async fn generate_auth_url(
    pool: &DbPool,
    providers: &BankProviders,
    user_id: Uuid,
    account_id: Uuid,
) -> ApiResult<(String, String)> {
    let provider = truelayer(providers)?;

    let redirect_uri = std::env::var("TRUELAYER_REDIRECT_URI")
        .map_err(|_| ApiError::Configuration("TRUELAYER_REDIRECT_URI not set".to_string()))?;

    auth_url_for(pool, provider, user_id, account_id, &redirect_uri).await
}

/// Build the link the user follows to connect (or reconnect) an account's bank.
///
/// When the account's connection has expired, or is about to (see
/// [`BankProviderRecord::reconnect_due`]), and still holds a refresh token,
/// the provider's reauth link is tried first: it goes straight to the bank and
/// keeps the connection's bank accounts. If the provider refuses (non-UK bank,
/// or past the reauth window) this falls back to the first-time connect flow.
pub async fn auth_url_for(
    pool: &DbPool,
    provider: &dyn BankProvider,
    user_id: Uuid,
    account_id: Uuid,
    redirect_uri: &str,
) -> ApiResult<(String, String)> {
    let state_str = crate::utils::create_bank_oauth_state(user_id, account_id).map_err(|e| {
        ApiError::InternalWithMessage(format!("Failed to create OAuth state: {}", e))
    })?;

    let renewable = repositories::bank_provider::find_by_account_id(pool, account_id)
        .await?
        .filter(|r| r.user_id == user_id && can_renew(r));
    if let Some(refresh_token) = renewable.as_ref().and_then(decrypt_refresh_token) {
        match provider
            .generate_reauth_url(&refresh_token, &state_str, redirect_uri)
            .await
        {
            Ok(url) => return Ok((url, state_str)),
            Err(e) => tracing::info!(
                "Reauth link not available for account {}, using the connect flow: {}",
                account_id,
                e
            ),
        }
    }

    let auth_url = provider
        .generate_auth_url(&state_str, redirect_uri)
        .map_err(|e| {
            ApiError::InternalWithMessage(format!("Failed to generate auth URL: {}", e))
        })?;

    Ok((auth_url, state_str))
}

/// A connection whose consent expired (as opposed to one the user disconnected).
pub fn needs_reauth(record: &BankProviderRecord) -> bool {
    !record.is_active && record.disconnected_at.is_none()
}

/// A connection the user is asked to reconnect, so reconnecting it renews the
/// same consent: expired, or about to expire.
fn can_renew(record: &BankProviderRecord) -> bool {
    needs_reauth(record) || record.reconnect_due(Utc::now())
}

/// Handle the OAuth callback: exchange code for tokens, encrypt, and store provider.
///
/// If the account already has a connection (disconnected, expired or still
/// active), it is reconnected in place so its id and import history are kept.
/// Returns the catch-up sync job queued after reconnecting an expired
/// connection, if any (see [`complete_oauth_callback`]).
pub async fn handle_oauth_callback(
    pool: &DbPool,
    providers: &BankProviders,
    user_id: Uuid,
    account_id: Uuid,
    code: &str,
) -> ApiResult<Option<Uuid>> {
    let provider = truelayer(providers)?;

    let redirect_uri = std::env::var("TRUELAYER_REDIRECT_URI")
        .map_err(|_| ApiError::Configuration("TRUELAYER_REDIRECT_URI not set".to_string()))?;

    complete_oauth_callback(pool, provider, user_id, account_id, code, &redirect_uri).await
}

/// Exchange the callback's code and store the connection.
///
/// When this reconnects an expired (or soon to expire) connection, the linked bank
/// account is linked again if the bank still returns it (a reauth keeps the
/// same account ids), and a catch-up sync from shortly before the last sync is
/// queued. Its job id is returned. Otherwise (first connect, reconnect after a
/// disconnect, or the account is gone) the user picks the bank account as
/// before, and `None` is returned.
pub async fn complete_oauth_callback(
    pool: &DbPool,
    provider: &dyn BankProvider,
    user_id: Uuid,
    account_id: Uuid,
    code: &str,
    redirect_uri: &str,
) -> ApiResult<Option<Uuid>> {
    let previous = repositories::bank_provider::find_by_account_id(pool, account_id)
        .await?
        .filter(|r| r.user_id == user_id);

    let tokens = provider
        .exchange_code(code, redirect_uri)
        .await
        .map_err(|e| {
            tracing::error!("TrueLayer token exchange failed: {}", e);
            ApiError::InternalWithMessage(format!("Token exchange failed: {}", e))
        })?;

    // Build and encrypt credentials
    let creds = serde_json::json!({
        "access_token": tokens.access_token,
        "refresh_token": tokens.refresh_token,
        "token_expires_at": tokens.expires_at.map(|e| e.to_rfc3339()),
    });

    let encrypted = encryption::encrypt_credentials(&creds).map_err(|e| {
        tracing::error!("Failed to encrypt credentials: {}", e);
        ApiError::InternalWithMessage("Failed to encrypt credentials".to_string())
    })?;

    // Asked before the row changes: it is unlinked until the bank account is
    // linked again below.
    let consent_expiry = fetch_consent_expiry(provider, &tokens.access_token).await;

    let record = store_connection(
        pool,
        user_id,
        account_id,
        serde_json::Value::String(encrypted),
    )
    .await?;
    save_consent_expiry(pool, &record, consent_expiry).await;

    let Some(previous) = previous.filter(can_renew) else {
        return Ok(None);
    };
    let Some(external_id) = previous.external_account_id.clone() else {
        return Ok(None);
    };
    match provider.fetch_accounts(&tokens.access_token).await {
        Ok(accounts) if accounts.iter().any(|a| a.account_id == external_id) => {}
        Ok(_) => {
            tracing::info!(
                "Bank account {} is not in the reconnected bank's list; the user picks it again",
                external_id
            );
            return Ok(None);
        }
        Err(e) => {
            tracing::warn!(
                "Could not list bank accounts after reconnecting {}: {}. The user picks it again.",
                record.id,
                e
            );
            return Ok(None);
        }
    }
    repositories::bank_provider::update_external_account_id(pool, record.id, &external_id).await?;

    let account = repositories::account::find_by_id(pool, account_id).await?;
    if crate::services::account_service::ensure_not_archived(&account).is_err() {
        return Ok(None);
    }

    let input = serde_json::json!({
        "bank_provider_id": record.id.to_string(),
        "from_date": previous
            .last_sync_at
            .map(|t| (t - Duration::days(BACKFILL_OVERLAP_DAYS)).to_rfc3339()),
        "to_date": serde_json::Value::Null,
    });
    let job = repositories::background_job::BackgroundJobRepository::create_job(
        pool,
        crate::models::background_job::NewBackgroundJob {
            user_id,
            job_type: crate::types::JobType::BankSync,
            status: crate::types::JobStatus::Pending,
            previous_job_id: None,
            input: Some(input),
        },
    )?;
    tracing::info!(
        "Bank provider {} reauthorised; catch-up sync job {} queued",
        record.id,
        job.id
    );
    Ok(Some(job.id))
}

/// Store new OAuth credentials for an account's bank connection.
///
/// Reuses the account's existing connection row when there is one (never
/// deletes it): new credentials, active again, `disconnected_at` cleared,
/// `external_account_id` cleared so the bank account is picked again, and
/// `credentials_version` bumped. Otherwise creates the connection.
pub async fn store_connection(
    pool: &DbPool,
    user_id: Uuid,
    account_id: Uuid,
    credentials: serde_json::Value,
) -> ApiResult<BankProviderRecord> {
    if let Some(existing) =
        repositories::bank_provider::find_by_account_id(pool, account_id).await?
    {
        if existing.user_id != user_id {
            return Err(ApiError::NotFound("Account not found".to_string()));
        }
        let record = repositories::bank_provider::reconnect(pool, existing.id, credentials).await?;
        tracing::info!(
            "Bank provider {} reconnected for user {} account {}",
            record.id,
            user_id,
            account_id
        );
        return Ok(record);
    }

    let new_provider = NewBankProvider {
        user_id,
        account_id,
        provider_type: BankProviderType::TrueLayer,
        credentials,
        external_account_id: None,
        is_active: true,
    };

    let record = repositories::bank_provider::create(pool, new_provider).await?;

    tracing::info!(
        "TrueLayer bank provider created for user {} account {}",
        user_id,
        account_id
    );

    Ok(record)
}

// ─── Balance & Accounts ──────────────────────────────────────────────

/// Fetch current balance from the bank provider.
///
/// The pending payments come with it, and how the ledger compares without them. A bank that
/// doesn't share them, or fails to, still gives a balance.
pub async fn fetch_balance(
    pool: &DbPool,
    providers: &BankProviders,
    record: &BankProviderRecord,
) -> ApiResult<BankBalanceResponse> {
    ensure_connected(record)?;
    let external_account_id = record
        .external_account_id
        .as_deref()
        .ok_or_else(|| ApiError::BadRequest("No external bank account linked".to_string()))?;

    let provider = truelayer(providers)?;

    let (access_token, current) = get_valid_access_token(pool, record, provider).await?;

    let (balance, pending) = tokio::join!(
        provider.fetch_balance(&access_token, external_account_id),
        fetch_pending(provider, &access_token, external_account_id),
    );
    let balance = match balance {
        Ok(b) => b,
        Err(e) if e.is_reauth_required() => return Err(mark_reauth_required(pool, &current).await),
        Err(e) => {
            return Err(ApiError::InternalWithMessage(format!(
                "Failed to fetch balance: {}",
                e
            )));
        }
    };

    let (pending, amounts) = match pending {
        Ok(payments) => list_pending(pool, record, payments, &balance.currency).await?,
        Err(status) => (
            BankPending {
                status,
                count: None,
                total: None,
                payments: None,
            },
            PendingPayments::Unavailable,
        ),
    };
    let ledger = repositories::account::calculate_balance(pool, record.account_id).await?;

    Ok(BankBalanceResponse {
        comparison: bank_comparison::compare(&ledger, &balance, &amounts),
        current: format!("{:.2}", balance.current),
        available: balance.available.map(|a| format!("{:.2}", a)),
        currency: balance.currency,
        updated_at: balance.updated_at,
        pending,
    })
}

/// The payments the bank has not settled, or why they are missing. Never fails the balance or
/// the sync they belong to: a refusal here says nothing about the connection.
async fn fetch_pending(
    provider: &dyn BankProvider,
    access_token: &str,
    external_account_id: &str,
) -> Result<Vec<BankTransaction>, PendingStatus> {
    let asked = provider.fetch_pending_transactions(access_token, external_account_id);
    match tokio::time::timeout(PENDING_TIMEOUT, asked).await {
        Ok(Ok(payments)) => Ok(payments),
        Ok(Err(BankProviderError::NotSupported)) => Err(PendingStatus::Unsupported),
        Ok(Err(e)) => {
            tracing::warn!("Could not read the pending payments: {}", e);
            Err(PendingStatus::Failed)
        }
        Err(_) => {
            tracing::warn!("Timed out reading the pending payments");
            Err(PendingStatus::Failed)
        }
    }
}

/// The pending payments with the transactions that already are one of them, and their amounts
/// for the comparison.
async fn list_pending(
    pool: &DbPool,
    record: &BankProviderRecord,
    mut payments: Vec<BankTransaction>,
    currency: &str,
) -> ApiResult<(BankPending, PendingPayments)> {
    payments.sort_by_key(|p| std::cmp::Reverse(p.timestamp));
    let mut in_ledger = find_in_ledger(pool, record, &payments).await?;

    let amounts = payments.iter().all(|p| p.currency == currency).then(|| {
        payments
            .iter()
            .map(|p| PendingAmount {
                amount: p.amount.clone(),
                in_ledger: in_ledger.contains_key(&p.transaction_id),
            })
            .collect::<Vec<_>>()
    });
    let total: Option<BigDecimal> = amounts
        .as_ref()
        .map(|all| all.iter().map(|p| &p.amount).sum());

    let pending = BankPending {
        status: PendingStatus::Available,
        count: Some(payments.len()),
        total: total.map(|t| format!("{:.2}", t)),
        payments: Some(
            payments
                .into_iter()
                .map(|p| PendingPayment {
                    title: bank_title(p.merchant_name.as_deref(), &p.description),
                    amount: format!("{:.2}", p.amount),
                    currency: p.currency,
                    date: p.timestamp,
                    ledger_transaction: in_ledger.remove(&p.transaction_id),
                })
                .collect(),
        ),
    };
    let amounts = amounts.map_or(PendingPayments::OtherCurrency, PendingPayments::Amounts);
    Ok((pending, amounts))
}

/// Which pending payments the ledger already has, by the bank's id: those imported while
/// pending, and those that look like a transaction typed in by hand. Each transaction stands
/// for one payment only, the closest in time.
async fn find_in_ledger(
    pool: &DbPool,
    record: &BankProviderRecord,
    payments: &[BankTransaction],
) -> ApiResult<HashMap<String, LedgerMatch>> {
    if payments.is_empty() {
        return Ok(HashMap::new());
    }
    let ids = payments.iter().map(|p| p.transaction_id.clone()).collect();
    let mut found: HashMap<String, LedgerMatch> =
        repositories::bank_sync::find_links(pool, record.id, ids)
            .await?
            .into_iter()
            .map(|(external_id, (id, title))| (external_id, LedgerMatch { id, title }))
            .collect();

    let rows: Vec<FetchedBankTransaction> = payments
        .iter()
        .filter(|p| !found.contains_key(&p.transaction_id))
        .map(|p| fetched(p.clone(), true, false))
        .collect();
    let dates: HashMap<&str, DateTime<Utc>> = rows
        .iter()
        .map(|r| (r.external_id.as_str(), r.date))
        .collect();
    let mut pairs: Vec<_> =
        import_service::find_bank_matches(pool, record.user_id, record.account_id, &rows)
            .await?
            .into_iter()
            .flat_map(|m| {
                let date = dates[m.external_id.as_str()];
                m.candidates.into_iter().map(move |c| {
                    let apart = (c.days_apart, (c.date - date).num_seconds().abs());
                    (apart, m.external_id.clone(), c)
                })
            })
            .collect();
    pairs.sort_by_key(|(apart, _, _)| *apart);

    let mut taken = HashSet::new();
    for (_, external_id, c) in pairs {
        if !found.contains_key(&external_id) && taken.insert(c.transaction_id) {
            found.insert(
                external_id,
                LedgerMatch {
                    id: c.transaction_id,
                    title: c.title,
                },
            );
        }
    }
    Ok(found)
}

/// The title a bank row gets: its description, with the merchant in front unless it is in it.
fn bank_title(merchant: Option<&str>, description: &str) -> String {
    match merchant {
        Some(merchant) if !description.contains(merchant) => {
            format!("{} - {}", merchant, description)
        }
        _ => description.to_string(),
    }
}

/// A bank transaction as a sync report keeps it.
fn fetched(t: BankTransaction, pending: bool, already_imported: bool) -> FetchedBankTransaction {
    FetchedBankTransaction {
        external_id: t.transaction_id,
        description: t.description,
        amount: format!("{:.2}", t.amount),
        currency: t.currency,
        date: t.timestamp,
        transaction_type: t.transaction_type,
        merchant_name: t.merchant_name,
        category: t.category,
        already_imported,
        pending,
    }
}

/// Fetch external bank accounts from the provider (for linking after OAuth).
///
/// Decrypts credentials and calls the provider API.
pub async fn fetch_external_accounts(
    providers: &BankProviders,
    record: &BankProviderRecord,
) -> ApiResult<Json<Vec<ExternalBankAccountResponse>>> {
    ensure_connected(record)?;
    let provider = truelayer(providers)?;

    let access_token = decrypt_access_token(record)?;

    let accounts = provider
        .fetch_accounts(&access_token)
        .await
        .map_err(|e| ApiError::InternalWithMessage(format!("Failed to fetch accounts: {}", e)))?;

    let responses: Vec<ExternalBankAccountResponse> = accounts
        .into_iter()
        .map(|a| ExternalBankAccountResponse {
            account_id: a.account_id,
            account_name: a.display_name,
            account_type: a.account_type,
            currency: a.currency,
            account_number: a.account_number,
            sort_code: a.sort_code,
        })
        .collect();

    Ok(Json(responses))
}

// ─── Sync Report ─────────────────────────────────────────────────────

/// Parse a sync report from job result and re-check already_imported flags live.
///
/// Single DB query to get all imported IDs for the provider, then updates flags.
pub async fn get_sync_report_with_live_status(
    pool: &DbPool,
    job_result: &Option<serde_json::Value>,
) -> Option<BankSyncReport> {
    let result_json = job_result.as_ref()?;
    let mut report: BankSyncReport = serde_json::from_value(result_json.clone()).ok()?;

    // Re-check bank_sync_records to update stale already_imported flags
    if let Ok(provider_id) = Uuid::parse_str(&report.bank_provider_id) {
        if let Ok(imported_ids) =
            repositories::bank_sync::find_imported_ids(pool, provider_id).await
        {
            let imported_set: HashSet<String> = imported_ids.into_iter().collect();
            for txn in &mut report.transactions {
                txn.already_imported = imported_set.contains(&txn.external_id);
            }
            report.summary = BankSyncSummary::of(&report.transactions);
        }
    }

    Some(report)
}

// ─── Transaction Sync (Worker) ───────────────────────────────────────

/// Main entry point for bank sync (called by worker).
///
/// Fetches transactions and balance from the bank provider, checks for
/// previously-imported transactions, and builds a sync report.
pub async fn sync_bank_transactions(
    pool: &DbPool,
    providers: &HashMap<BankProviderType, Arc<dyn BankProvider>>,
    user_id: Uuid,
    bank_provider_id: Uuid,
    from_date: Option<DateTime<Utc>>,
    to_date: Option<DateTime<Utc>>,
) -> ApiResult<BankSyncReport> {
    tracing::info!(
        "Starting bank sync for user {} provider {}",
        user_id,
        bank_provider_id
    );

    // Step 1: Load bank provider record
    let provider_record = repositories::bank_provider::find_by_id(pool, bank_provider_id)
        .await?
        .ok_or_else(|| {
            ApiError::NotFound(format!("Bank provider {} not found", bank_provider_id))
        })?;

    if provider_record.user_id != user_id {
        return Err(ApiError::NotFound(format!(
            "Bank provider {} not found",
            bank_provider_id
        )));
    }

    if !provider_record.is_active {
        return Err(ApiError::BadRequest(
            "Bank provider is not active. Please reconnect.".to_string(),
        ));
    }

    // Archived accounts never sync (covers scheduled runs too).
    let account = repositories::account::find_by_id(pool, provider_record.account_id).await?;
    crate::services::account_service::ensure_not_archived(&account)?;

    // Step 2: Get the provider implementation
    let provider = providers
        .get(&provider_record.provider_type)
        .ok_or_else(|| {
            ApiError::InternalWithMessage(format!(
                "No implementation for provider type: {}",
                provider_record.provider_type
            ))
        })?;

    // Step 3: Get valid access token (auto-refresh if expired)
    let (access_token, current_record) =
        get_valid_access_token(pool, &provider_record, provider.as_ref()).await?;

    // Step 4: Get the external account ID
    let external_account_id = provider_record
        .external_account_id
        .as_deref()
        .ok_or_else(|| {
            ApiError::BadRequest(
                "No external bank account linked. Please link a bank account first.".to_string(),
            )
        })?;

    // Step 5: Fetch transactions
    let from = from_date.unwrap_or_else(|| Utc::now() - Duration::days(DEFAULT_LOOKBACK_DAYS));
    let to = to_date.unwrap_or_else(Utc::now);

    tracing::info!(
        "Fetching transactions from {} to {} for account {}",
        from,
        to,
        external_account_id
    );

    let bank_transactions = match retry_with_backoff(|| async {
        provider
            .fetch_transactions(&access_token, external_account_id, from, to)
            .await
    })
    .await
    {
        Ok(txns) => txns,
        Err(e) if e.is_reauth_required() => {
            return Err(mark_reauth_required(pool, &current_record).await);
        }
        Err(e) => return Err(fetch_transactions_error(e)),
    };

    tracing::info!("Fetched {} transactions", bank_transactions.len());

    // The payments the bank has not settled yet, listed beside the others. The bank has no
    // range for them, so the one asked for is applied here.
    let (pending_status, mut pending) =
        match fetch_pending(provider.as_ref(), &access_token, external_account_id).await {
            Ok(pending) => (PendingStatus::Available, pending),
            Err(status) => (status, Vec::new()),
        };
    // One that settles between the two requests is in both answers.
    let settled_ids: HashSet<&str> = bank_transactions
        .iter()
        .map(|t| t.transaction_id.as_str())
        .collect();
    pending.retain(|t| {
        !settled_ids.contains(t.transaction_id.as_str())
            && t.timestamp >= from
            && to_date.is_none_or(|to| t.timestamp <= to)
    });

    // Step 6: Fetch balance
    let balance = match retry_with_backoff(|| async {
        provider
            .fetch_balance(&access_token, external_account_id)
            .await
    })
    .await
    {
        Ok(bal) => Some(BankBalanceInfo {
            current: format!("{:.2}", bal.current),
            available: bal.available.map(|a| format!("{:.2}", a)),
            currency: bal.currency,
            updated_at: bal.updated_at,
        }),
        Err(e) => {
            tracing::warn!(
                "Failed to fetch balance: {}. Continuing without balance.",
                e
            );
            None
        }
    };

    // Step 7: Load previously-imported transaction IDs (single DB query)
    let imported_ids: HashSet<String> =
        repositories::bank_sync::find_imported_ids(pool, bank_provider_id)
            .await?
            .into_iter()
            .collect();

    tracing::info!(
        "Found {} previously imported transactions",
        imported_ids.len()
    );

    // Step 8: Build the sync report
    let transactions: Vec<FetchedBankTransaction> = pending
        .into_iter()
        .map(|t| (t, true))
        .chain(bank_transactions.into_iter().map(|t| (t, false)))
        .map(|(t, pending)| {
            let already_imported = imported_ids.contains(&t.transaction_id);
            fetched(t, pending, already_imported)
        })
        .collect();

    let consent_expiry = fetch_consent_expiry(provider.as_ref(), &access_token).await;

    // Step 9: Update last_sync_at — only if the connection did not change
    // (reconnect/disconnect) while we were fetching.
    if !repositories::bank_provider::update_last_sync(
        pool,
        bank_provider_id,
        current_record.credentials_version,
    )
    .await?
    {
        return Err(connection_changed_error());
    }
    save_consent_expiry(pool, &current_record, consent_expiry).await;

    let report = BankSyncReport {
        provider_type: provider_record.provider_type,
        account_name: provider_record
            .external_account_id
            .unwrap_or_else(|| "Unknown".to_string()),
        bank_provider_id: bank_provider_id.to_string(),
        account_id: provider_record.account_id.to_string(),
        balance,
        summary: BankSyncSummary::of(&transactions),
        transactions,
        pending_status: Some(pending_status),
    };

    tracing::info!(
        "Bank sync complete: {} fetched, {} new, {} pending, {} already imported",
        report.summary.total_fetched,
        report.summary.new_transactions,
        report.summary.pending,
        report.summary.already_imported
    );

    Ok(report)
}

// ─── Transaction Import ──────────────────────────────────────────────

/// Import selected transactions from a sync report into the user's account.
///
/// Decisions use the live link state, never the `already_imported` flag saved
/// in the job result, so importing from an older job, a second tab or a
/// double-click cannot create duplicates (#141).
pub async fn import_transactions(
    pool: &DbPool,
    user_id: Uuid,
    bank_provider_id: Uuid,
    account_id: Uuid,
    report: &BankSyncReport,
    selected_ids: &[String],
) -> ApiResult<BankImportResult> {
    let selected_set: HashSet<&str> = selected_ids.iter().map(|s| s.as_str()).collect();

    let mut errors: Vec<String> = Vec::new();
    let mut rows: Vec<LinkedImportRow> = Vec::new();

    for txn in &report.transactions {
        if !selected_set.contains(txn.external_id.as_str()) {
            continue;
        }

        let amount = match txn.amount.parse::<f64>() {
            Ok(a) => a,
            Err(e) => {
                errors.push(format!(
                    "Failed to parse amount for {}: {}",
                    txn.external_id, e
                ));
                continue;
            }
        };

        let amount_bd = bigdecimal::BigDecimal::try_from(amount)
            .unwrap_or_else(|_| bigdecimal::BigDecimal::from(0));

        let title = bank_title(txn.merchant_name.as_deref(), &txn.description);

        // The column holds 255 characters, not bytes.
        let title: String = title.chars().take(255).collect();

        let new_txn = NewTransaction {
            user_id,
            account_id,
            category_id: None,
            title,
            amount: amount_bd,
            date: txn.date,
            notes: txn
                .merchant_name
                .clone()
                .map(|m| format!("Imported from bank - Merchant: {}", m)),
            split_group_id: None,
        };

        rows.push(LinkedImportRow {
            external_id: txn.external_id.clone(),
            row: ImportRow {
                transaction: new_txn,
                transfer: None,
                splits: SplitPlan::default(),
            },
        });
    }

    let external_ids: Vec<String> = rows.iter().map(|r| r.external_id.clone()).collect();
    let outcomes = repositories::bank_sync::import_linked(
        pool,
        user_id,
        bank_provider_id,
        Vec::new(),
        rows,
        RowFailure::SkipRow,
    )
    .await?
    .ok_or_else(|| ApiError::NotFound("Bank provider not found".to_string()))?;

    let mut imported_count: i64 = 0;
    let mut skipped_count: i64 = 0;
    for (external_id, outcome) in external_ids.iter().zip(outcomes.rows) {
        match outcome {
            LinkedImportOutcome::Created(_) => imported_count += 1,
            LinkedImportOutcome::AlreadyImported => skipped_count += 1,
            LinkedImportOutcome::Failed(e) => errors.push(format!(
                "Failed to create transaction for {}: {}",
                external_id, e
            )),
        }
    }

    Ok(BankImportResult {
        imported_count,
        skipped_count,
        errors,
    })
}

/// Refuse to call the bank for a connection that is disconnected or expired.
fn ensure_connected(record: &BankProviderRecord) -> ApiResult<()> {
    if record.is_active {
        Ok(())
    } else {
        Err(ApiError::BadRequest(
            "Bank provider is not active. Please reconnect.".to_string(),
        ))
    }
}

/// The job error when the connection was reconnected or disconnected mid-sync.
fn connection_changed_error() -> ApiError {
    ApiError::BadRequest(
        "The bank connection changed while syncing. Please run the sync again.".to_string(),
    )
}

// ─── Internal Helpers ────────────────────────────────────────────────

/// Ask the provider when the consent lapses.
///
/// Best effort: `None` when it could not be read (the stored date is kept),
/// `Some(None)` when the bank gives no date.
async fn fetch_consent_expiry(
    provider: &dyn BankProvider,
    access_token: &str,
) -> Option<Option<DateTime<Utc>>> {
    let asked = provider.fetch_consent_expiry(access_token);
    match tokio::time::timeout(CONSENT_EXPIRY_TIMEOUT, asked).await {
        Ok(Ok(expiry)) => Some(expiry),
        Ok(Err(e)) => {
            tracing::warn!("Could not read the bank consent expiry: {}", e);
            None
        }
        Err(_) => {
            tracing::warn!("Timed out reading the bank consent expiry");
            None
        }
    }
}

/// Store what [`fetch_consent_expiry`] read. A failure is only logged; the
/// connect or sync it follows has already succeeded.
async fn save_consent_expiry(
    pool: &DbPool,
    record: &BankProviderRecord,
    expiry: Option<Option<DateTime<Utc>>>,
) {
    let Some(expiry) = expiry else { return };
    if let Err(e) = repositories::bank_provider::update_consent_expiry(
        pool,
        record.id,
        record.credentials_version,
        expiry,
    )
    .await
    {
        tracing::warn!("Could not store the bank consent expiry: {}", e);
    }
}

/// Decrypt the access token from a bank provider record.
fn decrypt_access_token(record: &BankProviderRecord) -> ApiResult<String> {
    let encrypted = record
        .credentials
        .as_str()
        .ok_or_else(|| ApiError::InternalWithMessage("Invalid credentials format".to_string()))?;

    let creds = encryption::decrypt_credentials(encrypted).map_err(|e| {
        tracing::error!("Failed to decrypt bank provider credentials: {}", e);
        ApiError::InternalWithMessage("Failed to decrypt credentials".to_string())
    })?;

    creds
        .get("access_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| {
            ApiError::InternalWithMessage("Missing access_token in credentials".to_string())
        })
}

/// The refresh token stored on a connection, if any (expired connections keep
/// theirs; disconnected ones have their credentials wiped).
fn decrypt_refresh_token(record: &BankProviderRecord) -> Option<String> {
    let encrypted = record.credentials.as_str()?;
    let creds = encryption::decrypt_credentials(encrypted)
        .map_err(|e| tracing::warn!("Failed to decrypt bank provider credentials: {}", e))
        .ok()?;
    creds
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// Get a valid access token, refreshing if expired.
async fn get_valid_access_token(
    pool: &DbPool,
    record: &BankProviderRecord,
    provider: &dyn BankProvider,
) -> ApiResult<(String, BankProviderRecord)> {
    let encrypted = record
        .credentials
        .as_str()
        .ok_or_else(|| ApiError::InternalWithMessage("Invalid credentials format".to_string()))?;

    let creds = encryption::decrypt_credentials(encrypted).map_err(|e| {
        tracing::error!("Failed to decrypt bank provider credentials: {}", e);
        ApiError::InternalWithMessage("Failed to decrypt credentials".to_string())
    })?;

    let access_token = creds
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            ApiError::InternalWithMessage("Missing access_token in credentials".to_string())
        })?
        .to_string();

    let refresh_token = creds
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let expires_at = creds
        .get("token_expires_at")
        .and_then(|v| v.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));

    // Check if token is expired or about to expire (5 minute buffer)
    let needs_refresh = expires_at
        .map(|exp| exp < Utc::now() + Duration::minutes(5))
        .unwrap_or(false);

    if needs_refresh {
        if let Some(ref rt) = refresh_token {
            tracing::info!("Access token expired, refreshing...");
            match provider.refresh_token(rt).await {
                Ok(new_tokens) => {
                    let new_creds = serde_json::json!({
                        "access_token": new_tokens.access_token,
                        "refresh_token": new_tokens.refresh_token.as_deref().unwrap_or(rt),
                        "token_expires_at": new_tokens.expires_at.map(|e| e.to_rfc3339()),
                    });

                    let encrypted_new =
                        encryption::encrypt_credentials(&new_creds).map_err(|e| {
                            ApiError::InternalWithMessage(format!(
                                "Failed to encrypt credentials: {}",
                                e
                            ))
                        })?;

                    let updated = repositories::bank_provider::update_credentials(
                        pool,
                        record.id,
                        record.credentials_version,
                        serde_json::Value::String(encrypted_new),
                    )
                    .await?
                    .ok_or_else(connection_changed_error)?;

                    return Ok((new_tokens.access_token, updated));
                }
                Err(BankProviderError::TokenExpired | BankProviderError::ReauthRequired) => {
                    tracing::warn!("Refresh token expired, deactivating bank provider");
                    return Err(mark_reauth_required(pool, record).await);
                }
                Err(e @ BankProviderError::ProviderUnavailable) => {
                    tracing::warn!("Failed to refresh token: {}", e);
                    return Err(ApiError::BadRequest(e.to_string()));
                }
                Err(e) => {
                    tracing::error!("Failed to refresh token: {}", e);
                    return Err(ApiError::InternalWithMessage(format!(
                        "Failed to refresh access token: {}",
                        e
                    )));
                }
            }
        } else {
            tracing::warn!("Token expired but no refresh token available");
            return Err(mark_reauth_required(pool, record).await);
        }
    }

    Ok((access_token, record.clone()))
}

/// The bank refused the connection's consent: mark it expired
/// (`is_active = false`, `disconnected_at` stays NULL) so the app offers a
/// reconnect and scheduled syncs pause, and return the plain job error.
///
/// Only writes if the connection is unchanged since `record` was read; a
/// reconnect during the sync keeps its new tokens (connection-changed error).
async fn mark_reauth_required(pool: &DbPool, record: &BankProviderRecord) -> ApiError {
    match repositories::bank_provider::deactivate(pool, record.id, record.credentials_version).await
    {
        Ok(true) => reauth_required_error(),
        Ok(false) => connection_changed_error(),
        Err(e) => e,
    }
}

/// The error shown when the user has to reconnect the bank.
fn reauth_required_error() -> ApiError {
    ApiError::BadRequest(BankProviderError::ReauthRequired.to_string())
}

/// Map a failed transaction fetch to an `ApiError`.
///
/// Errors the user can read and act on (the bank refusing how far back we
/// asked, the bank asking for access again, the bank being down for a while)
/// keep their plain message so the job shows the reason; the sync fails
/// outright and nothing is imported. The range is never shortened silently.
/// Raw provider bodies are only logged on the server.
pub fn fetch_transactions_error(e: BankProviderError) -> ApiError {
    if e.is_date_range_error()
        || e.is_reauth_required()
        || matches!(
            e,
            BankProviderError::ProviderUnavailable | BankProviderError::NotSupported
        )
    {
        ApiError::BadRequest(e.to_string())
    } else {
        ApiError::InternalWithMessage(format!("Failed to fetch transactions: {}", e))
    }
}

/// The error text stored on a failed bank sync job and shown to the user.
/// User-facing errors (bad request, validation) drop their HTTP-style prefix.
pub fn job_error_message(e: &ApiError) -> String {
    match e {
        ApiError::BadRequest(msg) | ApiError::Validation(msg) => {
            format!("Bank sync failed: {}", msg)
        }
        other => format!("Bank sync failed: {}", other),
    }
}

/// Reject a sync range that ends before it starts.
pub fn validate_sync_range(
    from_date: Option<DateTime<Utc>>,
    to_date: Option<DateTime<Utc>>,
) -> ApiResult<()> {
    if matches!((from_date, to_date), (Some(from), Some(to)) if from >= to) {
        return Err(ApiError::BadRequest(
            "The start date must be before the end date.".to_string(),
        ));
    }
    Ok(())
}

/// Retry a provider API call with exponential backoff for transient errors.
async fn retry_with_backoff<F, Fut, T>(f: F) -> Result<T, BankProviderError>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Result<T, BankProviderError>>,
{
    let mut last_error = BankProviderError::NetworkError("No attempts made".to_string());

    for attempt in 0..MAX_RETRIES {
        match f().await {
            Ok(result) => return Ok(result),
            Err(e) if e.is_retryable() && attempt < MAX_RETRIES - 1 => {
                let delay = std::time::Duration::from_millis(500 * 2u64.pow(attempt));
                tracing::warn!(
                    "Retryable error on attempt {}/{}: {}. Retrying in {:?}",
                    attempt + 1,
                    MAX_RETRIES,
                    e,
                    delay
                );
                tokio::time::sleep(delay).await;
                last_error = e;
            }
            Err(e) => return Err(e),
        }
    }

    Err(last_error)
}
