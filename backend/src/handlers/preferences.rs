use axum::{
    Json,
    extract::{Extension, State},
};

use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::{
        OperationType, ResourceType,
        user_preferences::{UpdateUserPreferencesRequest, UserPreferencesResponse},
    },
    services::preferences_service,
};

/// Read preferences (defaults when never saved)
/// GET /preferences
///
/// Open to any API key, so the default accounts are only shown to one that may read accounts.
pub async fn get(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
) -> Result<Json<UserPreferencesResponse>, ApiError> {
    let mut prefs = preferences_service::get_preferences(&state.db, auth_context.user_id()).await?;
    if !auth_context.has_permission(ResourceType::Accounts, OperationType::Read) {
        prefs.default_accounts = None;
    }
    Ok(Json(prefs))
}

/// Save preferences (upsert)
/// PUT /preferences (session only: declared in `api::routes`)
pub async fn update(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<UpdateUserPreferencesRequest>,
) -> Result<Json<UserPreferencesResponse>, ApiError> {
    let prefs =
        preferences_service::update_preferences(&state.db, auth_context.user_id(), request).await?;
    Ok(Json(prefs))
}
