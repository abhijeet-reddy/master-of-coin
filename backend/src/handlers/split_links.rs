//! Splits that wait for the user to say what to do on a provider (#365).

use axum::{
    Json,
    extract::{Extension, Query, State},
};
use serde::Deserialize;

use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::split_link::{ResolveLinksRequest, ResolvedLink, WaitingLink, WaitingMatches},
    repositories,
    services::{split_links, split_matching::Reads},
};

/// What waits. Asks no provider, so the app can show the count everywhere.
/// GET /split-links
pub async fn list(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
) -> Result<Json<Vec<WaitingLink>>, ApiError> {
    repositories::split_link_review::list_waiting(&state.db, auth_context.user_id())
        .await
        .map(Json)
}

#[derive(Debug, Deserialize)]
pub struct MatchesQuery {
    /// Ask the provider again, also when it was asked a moment ago
    #[serde(default)]
    fresh: bool,
}

/// The expenses each waiting split may be on. Looked up now, never stored.
/// GET /split-links/matches
pub async fn matches(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Query(query): Query<MatchesQuery>,
) -> Result<Json<Vec<WaitingMatches>>, ApiError> {
    let reads = if query.fresh {
        Reads::Fresh
    } else {
        Reads::Recent
    };
    split_links::waiting_matches(&state, auth_context.user_id(), reads)
        .await
        .map(Json)
}

/// Answer many at once. The result has one entry for each, in the same order.
/// POST /split-links/resolve
pub async fn resolve(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<ResolveLinksRequest>,
) -> Result<Json<Vec<ResolvedLink>>, ApiError> {
    split_links::resolve(&state, auth_context.user_id(), request.links)
        .await
        .map(Json)
}
