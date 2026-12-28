use super::analytics::parse_tz;
use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    services::analytics_service::{self, DashboardSummary},
};
use axum::{
    Json,
    extract::{Extension, Query, State},
};
use chrono::Utc;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct DashboardQuery {
    /// IANA time zone (e.g. `Europe/Dublin`) that defines the current
    /// calendar month for the category breakdown. Default: UTC.
    pub tz: Option<String>,
}

/// Get dashboard summary for the authenticated user
/// GET /dashboard?tz=Europe/Dublin
pub async fn get_summary(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Query(query): Query<DashboardQuery>,
) -> Result<Json<DashboardSummary>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Fetching dashboard summary for user {}", user_id);

    let tz = parse_tz(query.tz.as_deref())?;

    let summary = analytics_service::get_dashboard_summary(
        &state.db,
        user_id,
        Utc::now(),
        tz,
        &*state.exchange_rate_provider,
    )
    .await?;

    Ok(Json(summary))
}
