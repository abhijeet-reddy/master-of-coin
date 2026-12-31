use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::split_match::{SplitMatchRequest, SplitMatchResponse},
    services::split_matching::{self, Reads},
};
use axum::{
    Json,
    extract::{Extension, State},
};

/// Find the expenses that splits may already be on, before they are saved
/// POST /split-matches
///
/// Reads the split providers and writes nothing. A provider that can't be read is not an
/// error: its entry says so.
pub async fn preview(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<SplitMatchRequest>,
) -> Result<Json<SplitMatchResponse>, ApiError> {
    request.check()?;
    split_matching::preview(&state, auth_context.user_id(), &request.rows, Reads::Recent)
        .await
        .map(|rows| Json(SplitMatchResponse { rows }))
}
