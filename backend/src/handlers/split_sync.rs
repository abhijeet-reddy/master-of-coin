use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::{
        TransactionResponse,
        split_sync_record::{
            ResolveMismatchRequest, SplitSyncRecord, SplitSyncStatusResponse,
            SyncExternalExpenseRequest,
        },
    },
    repositories,
    repositories::split_sync_record::SplitSyncRecordRepository,
    services::split_provider,
};
use axum::{
    Json,
    extract::{Extension, Path, State},
};
use std::collections::HashMap;
use uuid::Uuid;

/// Describe sync records to the client, each with its own provider's type and link (#178).
async fn status_responses(
    state: &AppState,
    records: Vec<SplitSyncRecord>,
) -> Result<Vec<SplitSyncStatusResponse>, ApiError> {
    let provider_ids = records.iter().map(|r| r.split_provider_id).collect();
    let providers: HashMap<Uuid, _> =
        repositories::split_provider::find_by_ids(&state.db, provider_ids)
            .await?
            .into_iter()
            .map(|provider| (provider.id, provider))
            .collect();

    records
        .into_iter()
        .map(|record| {
            // The foreign key makes this unreachable, short of a disconnect racing the read.
            let provider = providers
                .get(&record.split_provider_id)
                .ok_or_else(|| ApiError::NotFound("Split provider not found".to_string()))?;
            let external_url = record.external_expense_id.as_deref().and_then(|id| {
                split_provider::expense_url(
                    provider,
                    id,
                    state.config.splitpro_public_url.as_deref(),
                )
            });

            Ok(SplitSyncStatusResponse {
                id: record.id,
                transaction_split_id: record.transaction_split_id,
                split_provider_id: record.split_provider_id,
                provider_type: provider.provider_type,
                sync_status: record.status(),
                external_expense_id: record.external_expense_id,
                last_sync_at: record.last_sync_at,
                last_error: record.last_error,
                retry_count: record.retry_count,
                external_url,
            })
        })
        .collect()
}

/// Fill `remaining_expenses` on trashed transactions (#262). `transactions` must already
/// be limited to the user's own.
pub(super) async fn add_remaining_expenses(
    state: &AppState,
    transactions: &mut [TransactionResponse],
) -> Result<(), ApiError> {
    let ids: Vec<Uuid> = transactions.iter().map(|t| t.id).collect();
    let (owners, records): (Vec<Uuid>, Vec<SplitSyncRecord>) =
        SplitSyncRecordRepository::find_remaining_expenses(&state.db, &ids)?
            .into_iter()
            .unzip();

    let mut by_transaction: HashMap<Uuid, Vec<SplitSyncStatusResponse>> = HashMap::new();
    for (owner, expense) in owners
        .into_iter()
        .zip(status_responses(state, records).await?)
    {
        by_transaction.entry(owner).or_default().push(expense);
    }
    for transaction in transactions {
        transaction.remaining_expenses = by_transaction.remove(&transaction.id).unwrap_or_default();
    }
    Ok(())
}

/// Get sync status for a transaction split
///
/// Someone else's split answers like an unknown one: an empty list (#211).
///
/// GET /splits/:id/sync-status
pub async fn get_sync_status(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(split_id): Path<Uuid>,
) -> Result<Json<Vec<SplitSyncStatusResponse>>, ApiError> {
    tracing::debug!("Fetching sync status for split {}", split_id);

    let records = SplitSyncRecordRepository::find_by_split_id_for_user(
        &state.db,
        split_id,
        auth_context.user_id(),
    )?;

    Ok(Json(status_responses(&state, records).await?))
}

/// Retry a failed sync for a transaction split
/// POST /splits/:id/retry-sync
pub async fn retry_sync(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(sync_record_id): Path<Uuid>,
) -> Result<Json<SplitSyncStatusResponse>, ApiError> {
    tracing::info!("Retrying sync for record {}", sync_record_id);

    let sync_service = state
        .split_sync
        .as_ref()
        .ok_or_else(|| ApiError::Configuration("Split sync service not configured".to_string()))?;

    // `SplitSyncService` works on ids alone, so the owner is checked here (#211).
    SplitSyncRecordRepository::ensure_owned(&state.db, sync_record_id, auth_context.user_id())?;

    let record = sync_service.retry_failed_sync(sync_record_id).await?;

    let response = status_responses(&state, vec![record])
        .await?
        .pop()
        .ok_or(ApiError::Internal)?;

    Ok(Json(response))
}

/// Sync a transaction's splits with the external split provider.
///
/// Single entry point for syncing. Flow:
/// 1. If already linked to an external expense → fetch it and compare splits
///    - If splits match → "synced" (already in sync)
///    - If splits differ → "mismatch" (returns both sides' details)
/// 2. If not linked → search provider for matching expenses (same amount, ±3 days)
///    - If exact match found → "linked" (auto-links)
///    - If amount matches but splits differ → "mismatch"
///    - If no match → "created" (creates new expense)
///
/// POST /transactions/:id/sync-split
pub async fn sync_split(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(transaction_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    tracing::info!("Syncing split for transaction {}", transaction_id);

    let sync_service = state
        .split_sync
        .as_ref()
        .ok_or_else(|| ApiError::Configuration("Split sync service not configured".to_string()))?;

    repositories::transaction::ensure_owned(&state.db, transaction_id, auth_context.user_id())?;

    let result = sync_service.sync_transaction(transaction_id).await?;

    Ok(Json(result))
}

/// Import a Splitwise expense where someone else paid as a "paid by others" debt transaction.
///
/// Fetches the expense from Splitwise, detects who paid, and creates a local DEBT
/// account transaction with debt_transaction_metadata linking to the payer.
///
/// Idempotent: if the expense is already linked, returns "already_linked".
///
/// POST /integrations/splitwise/sync-external-expense
pub async fn sync_external_expense(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(body): Json<SyncExternalExpenseRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!(
        "Syncing external expense {} for user {}",
        body.external_expense_id,
        user_id
    );

    let sync_service = state
        .split_sync
        .as_ref()
        .ok_or_else(|| ApiError::Configuration("Split sync service not configured".to_string()))?;

    // Get the user's Splitwise provider
    let provider = repositories::split_provider::find_by_user_and_type(
        &state.db,
        user_id,
        crate::types::SplitProviderType::Splitwise,
    )
    .await?
    .ok_or_else(|| ApiError::NotFound("Splitwise not connected".to_string()))?;

    if !provider.is_active {
        return Err(ApiError::BadRequest(
            "Splitwise provider is inactive. Please reconnect.".to_string(),
        ));
    }

    // Fetch the expense from Splitwise
    let expense = sync_service
        .fetch_linked_expense(provider.id, &body.external_expense_id)
        .await?
        .ok_or_else(|| {
            ApiError::NotFound(format!(
                "Expense {} not found on Splitwise",
                body.external_expense_id
            ))
        })?;

    // Import the expense as a debt transaction
    let result = sync_service
        .sync_external_expense(user_id, &expense, provider.id)
        .await?;

    Ok(Json(result))
}

/// Resolve a split mismatch by pushing local data to provider or pulling provider data locally.
///
/// POST /transactions/:id/resolve-split-mismatch
pub async fn resolve_split_mismatch(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(transaction_id): Path<Uuid>,
    Json(body): Json<ResolveMismatchRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    tracing::info!(
        "Resolving split mismatch for transaction {} with action: {}",
        transaction_id,
        body.action
    );

    let sync_service = state
        .split_sync
        .as_ref()
        .ok_or_else(|| ApiError::Configuration("Split sync service not configured".to_string()))?;

    repositories::transaction::ensure_owned(&state.db, transaction_id, auth_context.user_id())?;

    let result = sync_service
        .resolve_mismatch(transaction_id, &body.external_expense_id, &body.action)
        .await?;

    Ok(Json(result))
}
