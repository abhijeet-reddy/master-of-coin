use axum::http::{HeaderName, Method};
use tower_http::cors::CorsLayer;

/// Creates a CORS layer for the application
///
/// This configuration:
/// - Allows all origins (should be restricted in production)
/// - Allows common HTTP methods (GET, POST, PUT, PATCH, DELETE, OPTIONS)
/// - Exposes `X-Total-Count` so browser clients can read list totals
/// - Allows all headers
/// - Allows credentials (cookies, authorization headers)
///
/// # Production Considerations
///
/// In production, you should:
/// - Restrict allowed origins to specific domains
/// - Use environment variables to configure allowed origins
/// - Consider using `allow_origin()` with specific origins instead of `Any`
pub fn create_cors_layer() -> CorsLayer {
    use axum::http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};

    // For development, allow localhost origins
    // In production, this should be configured via environment variables
    let allowed_origins = [
        "http://localhost:3000".parse().unwrap(),
        "http://127.0.0.1:3000".parse().unwrap(),
    ];

    CorsLayer::new()
        .allow_origin(allowed_origins)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        // `Idempotency-Key` makes a resent transaction create safe (#124); without it
        // here the dev server's preflight would refuse every create.
        .allow_headers([
            AUTHORIZATION,
            CONTENT_TYPE,
            ACCEPT,
            HeaderName::from_static("idempotency-key"),
            super::external_writes::EXTERNAL_WRITES_HEADER,
        ])
        // The v2 client reads list totals from this header (finding 6ecd241a).
        .expose_headers([HeaderName::from_static("x-total-count")])
        .allow_credentials(true)
}
