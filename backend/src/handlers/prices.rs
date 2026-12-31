//! Market prices: finding symbols, refreshing, and the keys of the price sources (#418).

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
        InstrumentPrice, InstrumentRequest, InstrumentSearch, InstrumentSearchQuery,
        PriceRefreshReport, PriceSourceResponse, SetPriceKeyRequest, ValuePreview,
        ValuePreviewQuery,
    },
    services::{holding_service, price_service::PriceService},
    types::PriceSourceType,
};

/// Find a stock, fund or coin. Uses one of the user's daily lookups
/// GET /instruments/search?q=
pub async fn search(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Query(query): Query<InstrumentSearchQuery>,
) -> Result<Json<InstrumentSearch>, ApiError> {
    let found = PriceService::of(&state)
        .search(auth_context.user_id(), &query.q)
        .await?;
    Ok(Json(found))
}

/// The latest price of an instrument, fetched and stored when it is missing
/// GET /instruments/price?symbol=&exchange=&kind=&price_currency=
pub async fn price(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Query(query): Query<InstrumentRequest>,
) -> Result<Json<InstrumentPrice>, ApiError> {
    let price = PriceService::of(&state)
        .preview_price(auth_context.user_id(), query)
        .await?;
    Ok(Json(price))
}

/// What units, a price and cash add up to
/// GET /instruments/value?units=&price=&price_currency=&cash=&currency=
pub async fn value(
    State(state): State<AppState>,
    Query(query): Query<ValuePreviewQuery>,
) -> Result<Json<ValuePreview>, ApiError> {
    Ok(Json(PriceService::of(&state).preview_value(query).await?))
}

/// Fetch new prices for an account
/// POST /accounts/:id/prices/refresh
pub async fn refresh(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(account_id): Path<Uuid>,
) -> Result<Json<PriceRefreshReport>, ApiError> {
    let user_id = auth_context.user_id();
    holding_service::owned_account(&state.db, user_id, account_id).await?;
    let report = PriceService::of(&state)
        .refresh(user_id, Some(account_id))
        .await?;
    Ok(Json(report))
}

/// The price sources, and which of them have a key
/// GET /price-sources
pub async fn list_sources(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
) -> Result<Json<Vec<PriceSourceResponse>>, ApiError> {
    let sources = PriceService::of(&state)
        .list_sources(auth_context.user_id())
        .await?;
    Ok(Json(sources))
}

/// Store the user's key for a price source
/// PUT /price-sources/:source
pub async fn set_key(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(source): Path<PriceSourceType>,
    Json(request): Json<SetPriceKeyRequest>,
) -> Result<Json<Vec<PriceSourceResponse>>, ApiError> {
    let prices = PriceService::of(&state);
    let user_id = auth_context.user_id();
    prices.set_key(user_id, source, &request.api_key).await?;
    Ok(Json(prices.list_sources(user_id).await?))
}

/// Forget the key for a price source. Stored prices stay
/// DELETE /price-sources/:source
pub async fn delete_key(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(source): Path<PriceSourceType>,
) -> Result<StatusCode, ApiError> {
    PriceService::of(&state)
        .delete_key(auth_context.user_id(), source)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
