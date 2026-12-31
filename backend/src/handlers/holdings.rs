//! Accounts valued by units x market price (#418).

use axum::{
    Json,
    extract::{Extension, Path, Query, State},
    http::StatusCode,
};
use uuid::Uuid;

use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::holding::{
        AccountHoldings, AddHoldingRequest, HoldingChangeRequest, SetPriceRequest,
        SetValueMethodRequest, ValueHistory, ValueHistoryQuery,
    },
    services::{holding_service, price_service::PriceService},
};

/// Every write answers with the account's holdings as they are now.
async fn holdings_now(
    state: &AppState,
    user_id: Uuid,
    account_id: Uuid,
) -> Result<Json<AccountHoldings>, ApiError> {
    let holdings = holding_service::view(&state.db, user_id, account_id).await?;
    Ok(Json(holdings))
}

/// Switch between units x price and a value that follows the transactions
/// PUT /accounts/:id/value-method
pub async fn set_value_method(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(account_id): Path<Uuid>,
    Json(request): Json<SetValueMethodRequest>,
) -> Result<Json<AccountHoldings>, ApiError> {
    let user_id = auth_context.user_id();
    let prices = PriceService::of(&state);
    holding_service::set_method(&state.db, &prices, user_id, account_id, request).await?;
    holdings_now(&state, user_id, account_id).await
}

/// Units, prices, cash and the dated changes
/// GET /accounts/:id/holdings
pub async fn list(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(account_id): Path<Uuid>,
) -> Result<Json<AccountHoldings>, ApiError> {
    holdings_now(&state, auth_context.user_id(), account_id).await
}

/// Add a stock, fund or coin
/// POST /accounts/:id/holdings
pub async fn add(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(account_id): Path<Uuid>,
    Json(request): Json<AddHoldingRequest>,
) -> Result<(StatusCode, Json<AccountHoldings>), ApiError> {
    let user_id = auth_context.user_id();
    let prices = PriceService::of(&state);
    holding_service::add_holding(&state.db, &prices, user_id, account_id, request).await?;
    let holdings = holdings_now(&state, user_id, account_id).await?;
    Ok((StatusCode::CREATED, holdings))
}

/// Record units bought, sold or corrected, or a new cash total
/// POST /accounts/:id/holding-changes
pub async fn change(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(account_id): Path<Uuid>,
    Json(request): Json<HoldingChangeRequest>,
) -> Result<(StatusCode, Json<AccountHoldings>), ApiError> {
    let user_id = auth_context.user_id();
    holding_service::change(&state.db, user_id, account_id, request).await?;
    let holdings = holdings_now(&state, user_id, account_id).await?;
    Ok((StatusCode::CREATED, holdings))
}

/// The account's value day by day
/// GET /accounts/:id/value-history?days=90
pub async fn value_history(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(account_id): Path<Uuid>,
    Query(query): Query<ValueHistoryQuery>,
) -> Result<Json<ValueHistory>, ApiError> {
    let history =
        holding_service::value_history(&state.db, auth_context.user_id(), account_id, query.days)
            .await?;
    Ok(Json(history))
}

/// Remove a holding that was added by mistake, with its changes
/// DELETE /holdings/:id
pub async fn remove(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(holding_id): Path<Uuid>,
) -> Result<Json<AccountHoldings>, ApiError> {
    let user_id = auth_context.user_id();
    let account_id = holding_service::remove_holding(&state.db, user_id, holding_id).await?;
    holdings_now(&state, user_id, account_id).await
}

/// Type a price, used until a newer one is fetched
/// PUT /holdings/:id/price
pub async fn set_price(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(holding_id): Path<Uuid>,
    Json(request): Json<SetPriceRequest>,
) -> Result<Json<AccountHoldings>, ApiError> {
    let user_id = auth_context.user_id();
    let prices = PriceService::of(&state);
    let account_id =
        holding_service::set_price(&state.db, &prices, user_id, holding_id, request.price).await?;
    holdings_now(&state, user_id, account_id).await
}
