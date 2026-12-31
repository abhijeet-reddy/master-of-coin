//! Vesting schedules (#379).

use axum::{
    Json,
    extract::{Extension, Path, State},
};
use uuid::Uuid;

use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::{
        holding::AccountHoldings,
        vest::{DueVest, SetVestsRequest, VestAnswer},
    },
    services::{holding_service, vest_service},
};

/// The vests whose day has come and that nobody has answered
/// GET /vests/due
pub async fn due(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
) -> Result<Json<Vec<DueVest>>, ApiError> {
    let due = vest_service::due(&state.db, auth_context.user_id()).await?;
    Ok(Json(due))
}

/// Replace the vests of a holding that are still to come
/// PUT /holdings/:id/vests
pub async fn set_schedule(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(holding_id): Path<Uuid>,
    Json(request): Json<SetVestsRequest>,
) -> Result<Json<AccountHoldings>, ApiError> {
    let user_id = auth_context.user_id();
    let account_id = vest_service::set_schedule(&state.db, user_id, holding_id, request).await?;
    let holdings = holding_service::view(&state.db, user_id, account_id).await?;
    Ok(Json(holdings))
}

/// Say how many units arrived, that they haven't yet, or that they won't
/// POST /vests/:id/answer
pub async fn answer(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(vest_id): Path<Uuid>,
    Json(request): Json<VestAnswer>,
) -> Result<Json<AccountHoldings>, ApiError> {
    let user_id = auth_context.user_id();
    let account_id = vest_service::answer(&state.db, user_id, vest_id, request).await?;
    let holdings = holding_service::view(&state.db, user_id, account_id).await?;
    Ok(Json(holdings))
}
