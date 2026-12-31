use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::{
        AccountResponse, CreateAccountRequest, SetBalanceRequest, UpdateAccountRequest,
        account::{AccountsSummaryQuery, ListAccountsQuery},
    },
    services::{
        account_service,
        account_summary_service::{self, AccountsSummary},
        preferences_service,
        price_service::PriceService,
    },
};
use axum::{
    Json,
    extract::{Extension, Path, Query, State},
    http::StatusCode,
};
use uuid::Uuid;

/// List all accounts for the authenticated user
/// GET /accounts?include_archived=true
pub async fn list(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Query(query): Query<ListAccountsQuery>,
) -> Result<Json<Vec<AccountResponse>>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Listing accounts for user {}", user_id);

    let accounts =
        account_service::list_accounts(&state.db, user_id, query.include_archived).await?;

    Ok(Json(accounts))
}

/// Every account converted into one currency (the user's default), with the totals
/// GET /accounts/summary?currency=GBP
pub async fn summary(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Query(query): Query<AccountsSummaryQuery>,
) -> Result<Json<AccountsSummary>, ApiError> {
    let user_id = auth_context.user_id();
    let currency =
        preferences_service::currency_or_default(&state.db, user_id, query.currency).await;
    let summary = account_summary_service::get_accounts_summary(
        &state.db,
        user_id,
        currency,
        state.exchange_rate_provider.clone(),
    )
    .await?;

    Ok(Json(summary))
}

/// Create a new account
/// POST /accounts
pub async fn create(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<CreateAccountRequest>,
) -> Result<(StatusCode, Json<AccountResponse>), ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Creating account for user {}", user_id);

    let prices = PriceService::of(&state);
    let account = account_service::create_account(&state.db, &prices, user_id, request).await?;

    Ok((StatusCode::CREATED, Json(account)))
}

/// Get a single account by ID
/// GET /accounts/:id
pub async fn get(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<AccountResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::debug!("Fetching account {} for user {}", id, user_id);

    let account = account_service::get_account(&state.db, id, user_id).await?;

    Ok(Json(account))
}

/// Update an account
/// PUT /accounts/:id
pub async fn update(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(request): Json<UpdateAccountRequest>,
) -> Result<Json<AccountResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Updating account {} for user {}", id, user_id);

    let account = account_service::update_account(&state.db, id, user_id, request).await?;

    Ok(Json(account))
}

/// Delete an account
/// DELETE /accounts/:id
pub async fn delete(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Deleting account {} for user {}", id, user_id);

    account_service::delete_account(&state.db, id, user_id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Set the balance of an investment account
/// PUT /accounts/:id/balance
pub async fn set_balance(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(request): Json<SetBalanceRequest>,
) -> Result<Json<AccountResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Setting balance for account {} by user {}", id, user_id);

    let account = account_service::set_balance(&state.db, id, user_id, request).await?;

    Ok(Json(account))
}

/// Archive an account
/// POST /accounts/:id/archive
pub async fn archive(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<AccountResponse>, ApiError> {
    let account = account_service::archive_account(&state.db, id, auth_context.user_id()).await?;
    Ok(Json(account))
}

/// Unarchive an account
/// POST /accounts/:id/unarchive
pub async fn unarchive(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<AccountResponse>, ApiError> {
    let account = account_service::unarchive_account(&state.db, id, auth_context.user_id()).await?;
    Ok(Json(account))
}
