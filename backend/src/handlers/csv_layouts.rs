//! The CSV columns a user has matched, so the next file with the same ones needs no questions.

use axum::{Extension, Json, extract::State, http::StatusCode};

use crate::{
    AppState, auth::context::AuthContext, errors::ApiError, models::csv_layout::CsvLayout,
    repositories,
};

/// GET /api/v1/transactions/import/layouts
pub async fn list(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
) -> Result<Json<Vec<CsvLayout>>, ApiError> {
    let rows = repositories::csv_layout::list_by_user(&state.db, auth_context.user_id()).await?;
    let layouts = rows.into_iter().map(CsvLayout::try_from);
    Ok(Json(layouts.collect::<Result<_, _>>().map_err(|e| {
        tracing::error!("A stored CSV layout can't be read: {e}");
        ApiError::Internal
    })?))
}

/// Remember the columns of one kind of file, in place of what was chosen for it before.
///
/// PUT /api/v1/transactions/import/layouts
pub async fn save(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(layout): Json<CsvLayout>,
) -> Result<StatusCode, ApiError> {
    let row = layout.into_row(auth_context.user_id())?;
    repositories::csv_layout::upsert(&state.db, row).await?;
    Ok(StatusCode::NO_CONTENT)
}
