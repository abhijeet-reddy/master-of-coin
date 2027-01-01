//! The confirmation protocol around writes outside Master of Coin (#114).
//!
//! See [`crate::services::external_writes`] for how it works and why.

use axum::{
    Json,
    body::{Body, Bytes, to_bytes},
    extract::{OriginalUri, Request, State},
    http::{HeaderName, StatusCode, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use tower::ServiceExt;

use crate::{
    AppState,
    api::routes::api_router,
    auth::context::AuthContext,
    errors::ApiError,
    services::external_writes::{
        ConfirmedWrites, ExternalWrite, ExternalWriteMode, guard::GuardedProvider,
        rehearsal::Rehearsal,
    },
};

pub const EXTERNAL_WRITES_HEADER: HeaderName = HeaderName::from_static("x-external-writes");
const ASK: &str = "ask";
const CONFIRMED: &str = "confirmed";

/// Largest body that is kept to run a request twice: a full statement upload with room for
/// its multipart envelope. The handlers' own limits are lower.
pub const MAX_BODY: usize = 8 * 1024 * 1024;

/// Body of the `428` answer.
#[derive(Serialize)]
struct ConfirmationRequired {
    error: &'static str,
    writes: Vec<ExternalWrite>,
    /// Send the same request again with this as `X-External-Writes` to go ahead.
    confirm_with: String,
}

/// Runs inside `require_auth`, around every route that needs a sign-in.
///
/// - no header: the request is passed on untouched;
/// - `ask`: the request is rehearsed. If it would write anything elsewhere that the user
///   did not pick in the form already, nothing is saved and the answer is `428` with the
///   list;
/// - `confirmed <token>,<token>`: the request runs and only the listed writes are sent.
pub async fn confirm_external_writes(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if req.method().is_safe() || !req.headers().contains_key(EXTERNAL_WRITES_HEADER) {
        return next.run(req).await;
    }
    run_confirmed(state, req)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

async fn run_confirmed(state: AppState, req: Request) -> Result<Response, ApiError> {
    let (mut parts, body) = req.into_parts();
    let header = parts
        .headers
        .remove(EXTERNAL_WRITES_HEADER)
        .and_then(|value| value.to_str().map(str::to_string).ok())
        .unwrap_or_default();
    let asked = match header.split_once(' ').unwrap_or((&header, "")) {
        (ASK, "") => None,
        (CONFIRMED, tokens) => Some(
            tokens
                .split(',')
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .collect(),
        ),
        _ => {
            return Err(ApiError::BadRequest(format!(
                "X-External-Writes must be '{}' or '{} <tokens>'",
                ASK, CONFIRMED
            )));
        }
    };
    let user_id = parts
        .extensions
        .get::<AuthContext>()
        .ok_or(ApiError::Internal)?
        .user_id();
    let Ok(body) = to_bytes(body, MAX_BODY).await else {
        return Ok(StatusCode::PAYLOAD_TOO_LARGE.into_response());
    };

    let confirmed = match asked {
        Some(tokens) => ConfirmedWrites::new(tokens),
        None => {
            let rehearsal = Rehearsal::start(&state).await?;
            let response = dispatch(rehearsal.state(), &parts, body.clone()).await?;
            let found = rehearsal
                .finish(user_id, response.status().is_success())
                .await?;
            if !found.writes.is_empty() {
                let answer = ConfirmationRequired {
                    error: "This also changes something outside Master of Coin. Nothing was \
                            saved yet.",
                    writes: found.writes,
                    confirm_with: format!("{} {}", CONFIRMED, found.tokens.join(","))
                        .trim_end()
                        .to_string(),
                };
                return Ok((StatusCode::PRECONDITION_REQUIRED, Json(answer)).into_response());
            }
            // Refused, and it would be refused the same way again.
            if !response.status().is_success() {
                return Ok(response);
            }
            ConfirmedWrites::new(found.tokens)
        }
    };

    let split_sync = state.split_sync.as_ref().map(|service| {
        service
            .with_wrapped_providers(|provider| GuardedProvider::wrap(provider, confirmed.clone()))
    });
    let state = AppState {
        split_sync,
        external_writes: ExternalWriteMode::Confirmed(confirmed),
        ..state
    };
    dispatch(state, &parts, body).await
}

/// Run the request through the application's own routes with another state.
async fn dispatch(state: AppState, parts: &Parts, body: Bytes) -> Result<Response, ApiError> {
    let uri = parts
        .extensions
        .get::<OriginalUri>()
        .map_or_else(|| parts.uri.clone(), |original| original.0.clone());
    let mut request = Request::builder()
        .method(parts.method.clone())
        .uri(uri)
        .body(Body::from(body))
        .map_err(|_| ApiError::Internal)?;
    *request.headers_mut() = parts.headers.clone();
    Ok(match api_router(state).oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    })
}
