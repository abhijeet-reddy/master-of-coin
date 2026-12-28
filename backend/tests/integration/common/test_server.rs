//! Test server setup and lifecycle management for API integration tests.
//!
//! This module provides utilities to create and manage test instances of the Axum
//! application server for integration testing. It handles server lifecycle, database
//! setup, and provides convenient access to the test server.

use axum_test::TestServer;
use master_of_coin_backend::services::exchange_rate_service::{
    ExchangeRateProvider, MockExchangeRateProvider,
};
use master_of_coin_backend::{
    AppState, Config,
    api::routes::{create_router, create_router_with_static_dir},
};
use std::sync::Arc;

use super::get_test_database_url;

/// Creates a test server instance with a fresh database connection pool.
///
/// This function:
/// 1. Loads test configuration from environment variables
/// 2. Creates a new database connection pool
/// 3. Builds the Axum router with all routes
/// 4. Wraps it in a TestServer for easy HTTP testing
///
/// # Returns
///
/// A [`TestServer`] instance ready for making HTTP requests
///
/// # Panics
///
/// Panics if:
/// - Environment variables are not properly configured
/// - Database connection cannot be established
/// - Server cannot be created
///
/// # Example
///
/// ```no_run
/// use integration::common::test_server::create_test_server;
///
/// #[tokio::test]
/// async fn test_api_endpoint() {
///     let server = create_test_server().await;
///     let response = server.get("/api/v1/health").await;
///     assert_eq!(response.status_code(), 200);
/// }
/// ```
pub async fn create_test_server() -> TestServer {
    // Load test configuration
    let config = create_test_config();

    // ⛔ THE SHARED POOL, DIRECTLY. There is no local wrapper to revert.
    //
    // This used to call a one-line `create_test_db_pool()` that delegated to
    // `super::get_test_db_pool()`. The delegation was the whole fix for 426 of the 488
    // per-run pool constructions -- and `api::test_harness` claimed to prove it while being
    // structurally unable to: the build counter lives inside `get_test_db_pool`, so a wrapper
    // reverted to building its own pool would not have moved it and every assertion would
    // have stayed green.
    //
    // ⇒ Deleting the wrapper is cheaper than asserting it. A function whose only failure mode
    // is "someone stops it delegating" should not exist when the call it delegates to is this
    // short.
    let db_pool = super::get_test_db_pool();

    // Use mock exchange rate provider — no real API calls in tests
    let exchange_provider: Arc<dyn ExchangeRateProvider> =
        Arc::new(MockExchangeRateProvider::new());

    // Create application state with mock provider
    let state = AppState::with_exchange_provider(db_pool, config, exchange_provider);

    // Create router with all routes
    let app = create_router(state);

    // Wrap in TestServer for easy testing
    TestServer::new(app).expect("Failed to create test server")
}

/// The router [`create_test_server`] serves, for tests that inspect its routes (#181).
pub fn create_test_router() -> axum::Router {
    let exchange_provider: Arc<dyn ExchangeRateProvider> =
        Arc::new(MockExchangeRateProvider::new());
    create_router(AppState::with_exchange_provider(
        super::get_test_db_pool(),
        create_test_config(),
        exchange_provider,
    ))
}

/// Like [`create_test_server`], but on a caller-built pool.
///
/// For tests that need to observe the connections a request uses, e.g. a pool whose
/// connections count their queries (#110). Tokens issued by [`create_test_server`]
/// work here too: both use the same test config.
pub async fn create_test_server_with_pool(db_pool: master_of_coin_backend::DbPool) -> TestServer {
    let config = create_test_config();
    let exchange_provider: Arc<dyn ExchangeRateProvider> =
        Arc::new(MockExchangeRateProvider::new());
    let state = AppState::with_exchange_provider(db_pool, config, exchange_provider);
    TestServer::new(create_router(state)).expect("Failed to create test server")
}

/// Like [`create_test_server`], but with `split_sync` as the app's split sync service,
/// so a handler's provider calls reach a test's stub provider (#116).
pub async fn create_test_server_with_split_sync(
    split_sync: master_of_coin_backend::services::split_sync_service::SplitSyncService,
) -> TestServer {
    create_test_server_with_state(|state| state.split_sync = Some(split_sync)).await
}

/// Like [`create_test_server`], after `change` has replaced parts of the app state.
pub async fn create_test_server_with_state(change: impl FnOnce(&mut AppState)) -> TestServer {
    let config = create_test_config();
    let exchange_provider: Arc<dyn ExchangeRateProvider> =
        Arc::new(MockExchangeRateProvider::new());
    let mut state =
        AppState::with_exchange_provider(super::get_test_db_pool(), config, exchange_provider);
    change(&mut state);
    TestServer::new(create_router(state)).expect("Failed to create test server")
}

/// Like [`create_test_server`], but serves the frontend from `static_dir` so the
/// SPA fallback can be exercised against real files.
pub async fn create_test_server_with_static_dir(static_dir: &std::path::Path) -> TestServer {
    let config = create_test_config();
    let db_pool = super::get_test_db_pool();
    let exchange_provider: Arc<dyn ExchangeRateProvider> =
        Arc::new(MockExchangeRateProvider::new());
    let state = AppState::with_exchange_provider(db_pool, config, exchange_provider);

    let app = create_router_with_static_dir(state, static_dir);

    TestServer::new(app).expect("Failed to create test server")
}

/// Creates a test configuration with appropriate test settings.
///
/// This function loads configuration from environment variables but ensures
/// test-appropriate defaults are used. The JWT secret is loaded from the
/// environment or uses a test default.
///
/// # Returns
///
/// A [`Config`] instance configured for testing
///
/// # Panics
///
/// Panics if required environment variables are missing
fn create_test_config() -> Config {
    // Load .env file from parent directory
    dotenvy::from_filename("../.env").ok();

    let jwt_secret = std::env::var("JWT_SECRET")
        .unwrap_or_else(|_| "test_secret_key_at_least_32_characters_long_for_testing".to_string());

    Config {
        server: master_of_coin_backend::config::ServerConfig {
            host: "127.0.0.1".to_string(),
            port: 0, // Use random port for tests
        },
        database: master_of_coin_backend::config::DatabaseConfig {
            url: get_test_database_url(),
            max_connections: 5, // Fewer connections for tests
        },
        jwt: master_of_coin_backend::config::JwtConfig {
            secret: jwt_secret,
            expiration_hours: 24,
        },
        import: master_of_coin_backend::config::ImportConfig::default(),
        splitwise: None,
        encryption_key_configured: false,
        splitpro_public_url: None,
        soft_delete_retention_days: 30,
    }
}

/// Helper to get the base URL for a test server.
///
/// This is useful when you need to construct full URLs for testing
/// external HTTP clients or for logging purposes.
///
/// # Arguments
///
/// * `server` - Reference to the test server
///
/// # Returns
///
/// The base URL as a String (e.g., "http://127.0.0.1:12345")
///
/// # Example
///
/// ```no_run
/// use integration::common::test_server::{create_test_server, get_base_url};
///
/// #[tokio::test]
/// async fn test_with_base_url() {
///     let server = create_test_server().await;
///     let base_url = get_base_url(&server);
///     println!("Test server running at: {}", base_url);
/// }
/// ```
pub fn get_base_url(server: &TestServer) -> String {
    server
        .server_address()
        .expect("Failed to get server address")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_create_test_server() {
        let server = create_test_server().await;
        let response = server.get("/api/v1/auth/me").await;
        // Should get 401 for unauthenticated request, proving server is working
        assert_eq!(response.status_code().as_u16(), 401);
    }

    #[tokio::test]
    async fn test_server_responds() {
        let server = create_test_server().await;
        // Test that server is responsive (even if route doesn't exist)
        let response = server.get("/api/v1/nonexistent").await;
        // Should get some response, even if it's 404
        assert!(response.status_code().as_u16() >= 200);
    }
}
