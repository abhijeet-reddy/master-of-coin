//! Enforces a route's declared access policy.
//!
//! Applied by `api::route_table::RouteTable` to every route that is not public, inside
//! `require_auth`. Sessions pass every policy; API keys must satisfy it.

use axum::{Extension, extract::Request, middleware::Next, response::Response};

use crate::{
    auth::{context::AuthContext, policy::Policy},
    errors::ApiError,
};

/// Run the handler only if the caller satisfies `policy`.
///
/// # Errors
///
/// Returns [`ApiError::Forbidden`] naming the missing permission, or saying the route
/// needs a signed-in session.
pub async fn enforce_policy(
    policy: Policy,
    Extension(auth_context): Extension<AuthContext>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if let Err(denied) = policy.check(&auth_context) {
        tracing::warn!(
            "Access denied: user {} called {} {} without permission (policy: {:?}, API key: {})",
            auth_context.user_id(),
            request.method(),
            request.uri().path(),
            policy,
            auth_context
                .api_key_id()
                .map_or("N/A".to_string(), |id| id.to_string())
        );
        return Err(denied);
    }
    Ok(next.run(request).await)
}
