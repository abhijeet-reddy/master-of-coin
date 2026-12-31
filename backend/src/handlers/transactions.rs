use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::{
        CreateTransactionRequest, DeleteTransactionQuery, TransactionFilter, TransactionResponse,
        UpdateTransactionRequest,
        background_job::NewBackgroundJob,
        bulk_sync::{BulkSyncRequest, SyncAction, SyncItem},
        transaction::{BulkDeleteTransactionsRequest, BulkDeleteTransactionsResponse},
        transaction_split::TransactionSplitResponse,
    },
    repositories::{self, background_job::BackgroundJobRepository},
    services::{
        debt_transaction_service, split_links, split_sync_service::SplitSyncService,
        transaction_service,
    },
    types::{JobStatus, JobType},
};
use axum::{
    Json,
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::IntoResponse,
};
use uuid::Uuid;

/// Request header that makes `POST /transactions` safe to resend (#124).
const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

/// List transactions with optional filters
/// GET /transactions
///
/// Every response carries an `X-Total-Count` header with the total number of
/// matches for the given filters BEFORE the page limit, so any caller can tell
/// how many pages exist (this is the missing half of the endpoint's existing
/// limit/offset pagination). The response BODY is unchanged: still a bare array,
/// so existing callers keep working and simply ignore the header.
pub async fn list(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Query(filters): Query<TransactionFilter>,
) -> Result<axum::response::Response, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Listing transactions for user {}", user_id);

    // The total uses the SAME filters as the list (via the shared repo helper),
    // and is uncapped, so "N" in "showing 5 of N" is the true match count rather
    // than a post-cap figure.
    let total =
        transaction_service::count_transactions(&state.db, user_id, filters.clone()).await?;

    let in_trash = filters.is_deleted == Some(true);
    let mut transactions =
        transaction_service::list_transactions(&state.db, user_id, filters).await?;
    if in_trash {
        super::split_sync::add_remaining_expenses(&state, &mut transactions).await?;
    }

    let mut response = Json(transactions).into_response();
    if let Ok(value) = total.to_string().parse() {
        response.headers_mut().insert("X-Total-Count", value);
    }
    Ok(response)
}

/// Create a new transaction
/// POST /transactions
///
/// An optional `Idempotency-Key` header makes the create safe to resend (#124): a
/// second request with the same key returns the transaction the first one created,
/// with `200 OK` and `Idempotent-Replayed: true`, and writes and pushes nothing.
pub async fn create(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    headers: HeaderMap,
    Json(mut request): Json<CreateTransactionRequest>,
) -> Result<axum::response::Response, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Creating transaction for user {}", user_id);

    let idempotency_key = match headers.get(IDEMPOTENCY_KEY_HEADER) {
        Some(value) => Some(
            value
                .to_str()
                .map_err(|_| {
                    ApiError::BadRequest(
                        "Idempotency-Key must be visible ASCII characters".to_string(),
                    )
                })?
                .to_string(),
        ),
        None => None,
    };

    // A resend is answered with what the first request saved, so it is not checked again.
    let is_resend = match &idempotency_key {
        Some(key) => repositories::transaction::find_idempotent_transaction_id(
            &state.db,
            user_id,
            key.clone(),
        )
        .await?
        .is_some(),
        None => false,
    };
    if !is_resend {
        let row = split_links::row_for_create(&request);
        split_links::check(&state, user_id, vec![(row, &mut request.split_links)]).await?;
    }
    let links = request.split_links.clone();

    // Read the skip flag before `request` is moved into the service.
    let skip_split_sync = request.skip_split_sync;

    let created = transaction_service::create_transaction_idempotent(
        &state.db,
        user_id,
        request,
        idempotency_key,
    )
    .await?;
    let mut transaction = created.transaction;

    if created.replayed {
        // The first request already triggered its split sync; pushing again from a
        // retry is exactly the duplicate this key exists to prevent.
        let mut response = (StatusCode::OK, Json(transaction)).into_response();
        response
            .headers_mut()
            .insert("Idempotent-Replayed", HeaderValue::from_static("true"));
        return Ok(response);
    }

    // Trigger split sync if splits were created (fire-and-forget), unless the
    // caller explicitly opted out via skip_split_sync.
    if skip_split_sync {
        tracing::info!(
            "Skipping split sync for transaction {} (skip_split_sync=true)",
            transaction.id
        );
    } else if let Some(ref splits) = transaction.splits {
        if !splits.is_empty() {
            trigger_split_sync(state.split_sync.clone(), transaction.id).await;
        }
    }

    transaction.split_links = split_links::results(&state, transaction.id, &links).await?;

    Ok((StatusCode::CREATED, Json(transaction)).into_response())
}

/// Get a single transaction by ID
/// GET /transactions/:id
pub async fn get(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<TransactionResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::debug!("Fetching transaction {} for user {}", id, user_id);

    let transaction = transaction_service::get_transaction(&state.db, id, user_id).await?;

    Ok(Json(transaction))
}

/// Update a transaction
/// PUT /transactions/:id
pub async fn update(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(mut request): Json<UpdateTransactionRequest>,
) -> Result<Json<TransactionResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Updating transaction {} for user {}", id, user_id);

    if let Some(details) = &request.expense_details
        && let Some(amount) =
            debt_transaction_service::amount_of_details(&state.db, user_id, id, details).await?
    {
        request.amount = Some(amount);
    }

    if request
        .split_links
        .as_ref()
        .is_some_and(|links| !links.is_empty())
    {
        repositories::transaction::ensure_owned(&state.db, id, user_id)?;
        let row = split_links::row_for_edit(&state, id, &request).await?;
        let links = request.split_links.get_or_insert_default();
        split_links::check(&state, user_id, vec![(row, links)]).await?;
    }
    let links = request.split_links.clone().unwrap_or_default();

    if let Some(mut details) = request.expense_details.take() {
        // The details can change the amount, so the parts that divide it are saved with them.
        details.parts = request.parts.take();
        if details
            .parts
            .as_ref()
            .is_some_and(|parts| !parts.is_empty())
        {
            request.category_id = None;
        }
        debt_transaction_service::update_expense_details(&state.db, user_id, id, details).await?;
    }

    let mut transaction =
        transaction_service::update_transaction(&state.db, id, user_id, request).await?;

    // On update: if already linked → push updated splits to provider; if not → regular sync
    trigger_split_sync_on_update(state.split_sync.clone(), transaction.id).await;
    transaction.split_links = split_links::results(&state, transaction.id, &links).await?;

    Ok(Json(transaction))
}

/// Delete a transaction (soft-delete by default, permanent with `?is_permanent=true`)
/// DELETE /transactions/:id
/// DELETE /transactions/:id?is_permanent=true
pub async fn delete(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Query(query): Query<DeleteTransactionQuery>,
) -> Result<impl IntoResponse, ApiError> {
    let user_id = auth_context.user_id();

    if query.is_permanent == Some(true) {
        tracing::info!(
            "Permanently deleting transaction {} for user {}",
            id,
            user_id
        );

        // Same existence/ownership check (and status codes) as before.
        let existing = transaction_service::get_transaction(&state.db, id, user_id).await?;

        // The sync records go with the transaction (they cascade), and they are the
        // only pointer MOC has to the remote expenses. So any remote delete still
        // owed (the soft delete's, or an un-split's, that failed earlier) is finished
        // first. If one still fails, its record is marked failed with the reason and
        // the transaction stays in the trash, so the divergence stays visible and
        // retryable instead of vanishing with the records (#116, PRINCIPLES.md 1).
        // Each provider delete mirrors a local change that already committed; a
        // transaction outside the trash is refused below without touching the provider.
        if existing.deleted_at.is_some()
            && let Some(service) = state.split_sync.clone()
        {
            let soft = service.on_transaction_soft_deleted(id).await;
            let released = service.release_expenses(id).await;
            if let Err(e) = soft.and(released) {
                let reason = match e {
                    ApiError::External(message) => message,
                    other => other.to_string(),
                };
                return Err(ApiError::External(format!(
                    "Not permanently deleted: the expense could not be deleted on the split \
                     provider, so the transaction stays in the trash. {}",
                    reason
                )));
            }
        }

        transaction_service::permanent_delete_transaction(&state.db, id, user_id).await?;

        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        tracing::info!("Soft-deleting transaction {} for user {}", id, user_id);

        // Same existence/ownership check (and status codes) as before.
        transaction_service::get_transaction(&state.db, id, user_id).await?;

        let response = transaction_service::delete_transaction(&state.db, id, user_id).await?;

        // After the soft delete has committed: delete the remote expense(s) and keep
        // the sync records (marked deleted) so a restore can bring them back.
        trigger_split_sync_soft_deleted(state.split_sync.clone(), id).await;

        Ok((StatusCode::OK, Json(response)).into_response())
    }
}

/// Restore a soft-deleted transaction from trash
/// POST /transactions/:id/restore
pub async fn restore(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<TransactionResponse>), ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Restoring transaction {} for user {}", id, user_id);

    let response = transaction_service::restore_transaction(&state.db, id, user_id).await?;

    // After the restore has committed: bring the remote expense back too (undelete
    // where the provider can, otherwise a new expense the records re-point at).
    trigger_split_sync_restored(state.split_sync.clone(), id).await;

    Ok((StatusCode::OK, Json(response)))
}

/// Bulk create transactions using a single multi-row INSERT.
///
/// POST /transactions/bulk-create
///
/// Validates all transactions upfront, verifies ownership in batch,
/// then inserts all rows in a single atomic SQL statement.
///
/// Splits of the new transactions are sent to their providers by a bulk sync job (#367):
/// each one takes a few provider calls, too long to wait for with a whole statement.
pub async fn bulk_create(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(mut request): Json<crate::models::BulkCreateRequest>,
) -> Result<Json<crate::models::BulkCreateResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!(
        "Bulk creating {} transactions for user {}",
        request.transactions.len(),
        user_id
    );

    // Verify account belongs to user
    crate::services::account_service::get_account(&state.db, request.account_id, user_id).await?;

    let rows = request
        .transactions
        .iter_mut()
        .map(|row| {
            let mut look_for = split_links::row_for_create(&row.transaction);
            look_for.account_id = Some(request.account_id);
            (look_for, &mut row.transaction.split_links)
        })
        .collect();
    split_links::check(&state, user_id, rows).await?;

    // Use bulk insert service — single multi-row INSERT, atomic
    let created_transactions = transaction_service::bulk_create_transactions(
        &state.db,
        user_id,
        request.account_id,
        request.transactions,
        request.bank_sync_metadata,
    )
    .await?;

    let split_ids = created_transactions
        .transactions
        .iter()
        .filter(|t| {
            let to_sync = |s: &TransactionSplitResponse| !s.sync_skipped;
            t.splits.as_ref().is_some_and(|s| s.iter().any(to_sync))
        })
        .map(|t| t.id)
        .collect();
    let split_sync_job_id = queue_split_sync(&state, user_id, split_ids).await;

    let count = created_transactions.transactions.len();
    let errors = created_transactions.skipped_errors();

    Ok(Json(crate::models::BulkCreateResponse {
        success: true,
        data: crate::models::BulkCreateData {
            created: count,
            transfers: created_transactions.transfers,
            failed: 0,
            transactions: created_transactions.transactions,
            errors,
            linked: created_transactions.linked,
            link_errors: created_transactions.link_errors,
            split_sync_job_id,
        },
    }))
}

/// Queue the sync of imported splits. The transactions are saved by now, so a failure
/// here is only logged: an error would invite the caller to import them again.
async fn queue_split_sync(
    state: &AppState,
    user_id: Uuid,
    transaction_ids: Vec<Uuid>,
) -> Option<Uuid> {
    state.split_sync.as_ref()?;
    let queued = async {
        let ids =
            repositories::transaction::split_with_linked_people(&state.db, transaction_ids).await?;
        let ids = repositories::split_link_review::without_unanswered(&state.db, ids).await?;
        if ids.is_empty() {
            return Ok(None);
        }
        let request = BulkSyncRequest {
            items: ids
                .into_iter()
                .map(|id| SyncItem {
                    action: SyncAction::Push,
                    transaction_id: Some(id),
                    external_expense_id: None,
                    provider_type: None,
                })
                .collect(),
            confirmed_writes: state.external_writes.tokens_for_job(),
            keep_mismatches: true,
        };
        let input = serde_json::to_value(&request).map_err(|e| {
            tracing::error!("Failed to serialize bulk sync input: {}", e);
            ApiError::Internal
        })?;
        let job = BackgroundJobRepository::create_job(
            &state.db,
            NewBackgroundJob {
                user_id,
                job_type: JobType::BulkSync,
                status: JobStatus::Pending,
                previous_job_id: None,
                input: Some(input),
            },
        )?;
        Ok::<_, ApiError>(Some(job.id))
    };
    queued.await.unwrap_or_else(|e| {
        tracing::error!("Imported splits were not queued for sync: {}", e);
        None
    })
}

// --- Split Sync Helper Functions ---
// These are fire-and-forget: sync failures never block transaction operations.

/// Trigger split sync for a transaction (create, update, or re-sync).
///
/// Carries out what was chosen for each provider. A split nobody chose for is not sent: it
/// waits in Links to review (#365).
async fn trigger_split_sync(sync_service: Option<SplitSyncService>, transaction_id: Uuid) {
    if let Some(service) = sync_service {
        match service.sync_after_save(transaction_id).await {
            Ok(result) => {
                let status = result
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                tracing::info!("Split sync for transaction {}: {}", transaction_id, status);
            }
            Err(e) => {
                tracing::warn!(
                    "Split sync failed for transaction {}: {}",
                    transaction_id,
                    e
                );
            }
        }
    }
}

/// Trigger sync on transaction update.
///
/// If already linked to an external expense → pushes updated local splits.
/// If not linked → runs regular sync logic (search, link, or create).
async fn trigger_split_sync_on_update(
    sync_service: Option<SplitSyncService>,
    transaction_id: Uuid,
) {
    if let Some(service) = sync_service {
        match service.sync_on_update(transaction_id).await {
            Ok(result) => {
                let status = result
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                tracing::info!(
                    "Split sync on update for transaction {}: {}",
                    transaction_id,
                    status
                );
            }
            Err(e) => {
                tracing::warn!(
                    "Split sync failed on update for transaction {}: {}",
                    transaction_id,
                    e
                );
            }
        }
    }
}

/// After a soft delete commits: mirror it on the split provider.
///
/// A provider failure does not fail the request (the local delete stands); it is
/// recorded on the sync records as `failed` with the reason, where the user sees it
/// and can retry.
async fn trigger_split_sync_soft_deleted(
    sync_service: Option<SplitSyncService>,
    transaction_id: Uuid,
) {
    if let Some(service) = sync_service
        && let Err(e) = service.on_transaction_soft_deleted(transaction_id).await
    {
        tracing::warn!(
            "Remote delete failed for soft-deleted transaction {} (recorded as failed): {}",
            transaction_id,
            e
        );
    }
}

/// After a restore commits: mirror it on the split provider. Failures are recorded
/// on the sync records, as for the soft delete.
async fn trigger_split_sync_restored(sync_service: Option<SplitSyncService>, transaction_id: Uuid) {
    if let Some(service) = sync_service
        && let Err(e) = service.on_transaction_restored(transaction_id).await
    {
        tracing::warn!(
            "Remote restore failed for transaction {} (recorded as failed): {}",
            transaction_id,
            e
        );
    }
}

/// Soft-delete many transactions at once (max 500, one DB transaction)
/// POST /transactions/bulk-delete
pub async fn bulk_delete(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<BulkDeleteTransactionsRequest>,
) -> Result<Json<BulkDeleteTransactionsResponse>, ApiError> {
    let user_id = auth_context.user_id();
    let (response, splits) =
        transaction_service::bulk_delete_transactions(&state.db, user_id, request).await?;

    // Notify external split providers after the commit, once per transaction (the
    // remote expense belongs to the transaction, not to each split).
    let mut transaction_ids: Vec<Uuid> = splits.into_iter().map(|(id, _)| id).collect();
    transaction_ids.sort();
    transaction_ids.dedup();
    for transaction_id in transaction_ids {
        trigger_split_sync_soft_deleted(state.split_sync.clone(), transaction_id).await;
    }

    Ok(Json(response))
}
