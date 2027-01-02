//! API routing configuration.
//!
//! Every route is declared once, in [`api_routes`] or [`root_routes`], with its method,
//! path, access policy and handler:
//!
//! ```text
//! .get("/transactions", TRANSACTIONS_READ, handlers::transactions::list)
//! ```
//!
//! ## Access policies
//!
//! See [`crate::auth::policy`] for the definitions.
//!
//! - `Policy::Public`: no sign-in. Register, login, `/health`, and the three OAuth
//!   callbacks (browser redirects from the provider; the encrypted `state` parameter
//!   identifies the user).
//! - `Policy::AnyKey`: any valid API key or session. `GET /auth/me`,
//!   `GET /preferences`, `GET /version`, `GET /exchange-rates` and
//!   `GET /exchange-rates/into` only.
//! - `Policy::SessionOnly`: signed-in session; every API key gets 403. API key
//!   management, profile, password and saving preferences.
//! - `Policy::Scopes` (the `*_READ` / `*_WRITE` constants): a session, or an API key
//!   with every listed permission. Write does not include read.
//!
//! What each permission covers beyond its own resource:
//!
//! - **Transactions**: analytics, transfers, debt transactions, file and bank imports,
//!   drift detection, split sync, background jobs and schedules
//! - **Accounts**: bank connections, investment providers and portfolio sync
//! - **People**: debts, split groups, and Splitwise and SplitPro connections
//!
//! `/jobs` and `/schedules` serve every job type, so their handlers also apply
//! `job_type_read_policy` / `job_type_start_policy` for the type at hand.
//!
//! Sessions (JWT) have full access. Callers authenticate with
//! `Authorization: Bearer <JWT or API key>`.
use crate::{
    AppState,
    api::route_table::{RouteEntry, RouteTable},
    auth::policy::{
        ACCOUNTS_READ, ACCOUNTS_WRITE, BUDGETS_READ, BUDGETS_WRITE, CATEGORIES_READ,
        CATEGORIES_WRITE, COMPARE_BALANCE, DASHBOARD_READ, MATCH_SPLITS, PEOPLE_READ, PEOPLE_WRITE,
        Policy::{AnyKey, Public, SessionOnly},
        TRANSACTIONS_READ, TRANSACTIONS_WRITE,
    },
    errors::ApiError,
    handlers,
    middleware::external_writes::MAX_BODY,
};
use axum::{
    Router,
    extract::{DefaultBodyLimit, Request},
    handler::Handler,
    response::{IntoResponse, Response},
};
use http::StatusCode;
use std::{convert::Infallible, path::PathBuf};
use tower::{ServiceExt, service_fn};
use tower_http::services::{ServeDir, ServeFile};

/// Directory the production image copies the built frontend into.
const STATIC_DIR: &str = "/app/static";

/// Creates the main application router with all API routes.
///
/// # Arguments
///
/// * `state` - Application state containing database pool and configuration
///
/// # Returns
///
/// A configured [`Router`] ready to be served by Axum
pub fn create_router(state: AppState) -> Router {
    create_router_with_static_dir(state, STATIC_DIR)
}

/// Same as [`create_router`], but serves the frontend from `static_dir`.
///
/// Exists so tests can point the SPA fallback at a temporary directory.
pub fn create_router_with_static_dir(state: AppState, static_dir: impl Into<PathBuf>) -> Router {
    // API routes and the health check take precedence; everything else goes to the frontend.
    Router::new()
        .merge(api_router(state.clone()))
        .merge(root_routes().into_router(state))
        .fallback_service(frontend_service(static_dir.into()))
}

/// The API alone. A confirmed request is run through it a second time, with a state that
/// decides what it may write elsewhere (`middleware::external_writes`).
pub(crate) fn api_router(state: AppState) -> Router {
    api_routes().into_router(state)
}

/// Every route the application registers, with its declared policy.
pub fn route_policies() -> Vec<RouteEntry> {
    [api_routes(), root_routes()]
        .iter()
        .flat_map(|table| table.entries().to_vec())
        .collect()
}

/// Routes outside the API prefix.
fn root_routes() -> RouteTable {
    // Used by Docker and load balancers
    RouteTable::new("").get("/health", Public, handlers::health::check)
}

/// Everything under `/api/v1`.
#[rustfmt::skip] // one route per line, so policies can be read down the column
fn api_routes() -> RouteTable {
    RouteTable::new("/api/v1")
        // Sign-in
        .post("/auth/register", Public, handlers::auth::register)
        .post("/auth/login", Public, handlers::auth::login)

        // The signed-in user
        .get("/auth/me", AnyKey, handlers::auth::get_current_user)
        .patch("/auth/me", SessionOnly, handlers::auth::update_current_user)
        .post("/auth/change-password", SessionOnly, handlers::auth::change_password)
        .get("/preferences", AnyKey, handlers::preferences::get)
        .put("/preferences", SessionOnly, handlers::preferences::update)

        // API keys: a key can never list, create, change or revoke keys
        .get("/api-keys", SessionOnly, handlers::api_keys::list)
        .post("/api-keys", SessionOnly, handlers::api_keys::create)
        .get("/api-keys/:id", SessionOnly, handlers::api_keys::get)
        .patch("/api-keys/:id", SessionOnly, handlers::api_keys::update)
        .delete("/api-keys/:id", SessionOnly, handlers::api_keys::revoke)

        // Utilities
        .get("/version", AnyKey, handlers::version::get)
        .get("/exchange-rates", AnyKey, handlers::exchange_rates::get_exchange_rates)
        .get("/exchange-rates/into", AnyKey, handlers::exchange_rates::get_rates_into)

        // Dashboard and analytics
        .get("/dashboard", DASHBOARD_READ, handlers::dashboard::get_summary)
        .get("/analytics/net-worth", TRANSACTIONS_READ, handlers::analytics::net_worth)
        .get("/analytics/category-breakdown", TRANSACTIONS_READ, handlers::analytics::category_breakdown)
        .get("/analytics/net-worth-history", TRANSACTIONS_READ, handlers::analytics::net_worth_history)
        .get("/analytics/monthly", TRANSACTIONS_READ, handlers::analytics::monthly)
        .get("/analytics/spending-trend", TRANSACTIONS_READ, handlers::analytics::spending_trend)

        // Transactions
        .get("/transactions", TRANSACTIONS_READ, handlers::transactions::list)
        .post("/transactions", TRANSACTIONS_WRITE, handlers::transactions::create)
        .get("/transactions/:id", TRANSACTIONS_READ, handlers::transactions::get)
        .put("/transactions/:id", TRANSACTIONS_WRITE, handlers::transactions::update)
        .delete("/transactions/:id", TRANSACTIONS_WRITE, handlers::transactions::delete)
        .post("/transactions/:id/restore", TRANSACTIONS_WRITE, handlers::transactions::restore)
        // Max 500, one DB transaction
        .post("/transactions/bulk-delete", TRANSACTIONS_WRITE, handlers::transactions::bulk_delete)
        .post("/transactions/bulk-create", TRANSACTIONS_WRITE, handlers::transactions::bulk_create)
        .post("/transactions/import/parse", TRANSACTIONS_WRITE, handlers::import::parse_csv)
        .post("/transactions/import/statement", TRANSACTIONS_WRITE, handlers::import::read_statement.layer(DefaultBodyLimit::max(MAX_BODY)))
        .post("/transactions/import/check", TRANSACTIONS_WRITE, handlers::import::check_rows)
        .get("/transactions/import/layouts", TRANSACTIONS_READ, handlers::csv_layouts::list)
        .put("/transactions/import/layouts", TRANSACTIONS_WRITE, handlers::csv_layouts::save)

        // Transfers and debt transactions (paid by others)
        .post("/transfers", TRANSACTIONS_WRITE, handlers::transfers::create)
        .post("/transactions/:id/convert-to-transfer", TRANSACTIONS_WRITE, handlers::transfers::convert_to_transfer)
        .post("/debt-transactions", TRANSACTIONS_WRITE, handlers::debt_transactions::create)
        .put("/debt-transactions/:id/metadata", TRANSACTIONS_WRITE, handlers::debt_transactions::update_metadata)

        // Background jobs. The handlers also check the job type's own policy.
        .get("/jobs", TRANSACTIONS_READ, handlers::jobs::list_jobs)
        .get("/jobs/:id", TRANSACTIONS_READ, handlers::jobs::get_job)

        // Drift detection. Read is enough to start one: it only compares. Ignoring an item
        // changes what every later report counts, so that needs write.
        .post("/drift-detection", TRANSACTIONS_READ, handlers::drift_detection::start_drift_detection)
        .get("/drift-detection/:job_id", TRANSACTIONS_READ, handlers::drift_detection::get_drift_detection)
        .post("/drift-detection/:job_id/retry", TRANSACTIONS_READ, handlers::drift_detection::retry_drift_detection)
        .put("/drift-detection/:job_id/ignored", TRANSACTIONS_WRITE, handlers::drift_detection::set_ignored)

        // Bulk split sync
        .post("/sync", TRANSACTIONS_WRITE, handlers::bulk_sync::start_bulk_sync)
        .get("/sync/:job_id", TRANSACTIONS_READ, handlers::bulk_sync::get_bulk_sync)
        .post("/sync/:job_id/retry", TRANSACTIONS_WRITE, handlers::bulk_sync::retry_bulk_sync)

        // Schedules. The handlers also check the scheduled job type's own policy.
        .get("/schedules", TRANSACTIONS_READ, handlers::schedules::list_schedules)
        .post("/schedules", TRANSACTIONS_WRITE, handlers::schedules::create_schedule)
        .get("/schedules/:id", TRANSACTIONS_READ, handlers::schedules::get_schedule)
        .put("/schedules/:id", TRANSACTIONS_WRITE, handlers::schedules::update_schedule)
        .delete("/schedules/:id", TRANSACTIONS_WRITE, handlers::schedules::delete_schedule)
        .post("/schedules/:id/run", TRANSACTIONS_WRITE, handlers::schedules::run_schedule)

        // Accounts
        .get("/accounts", ACCOUNTS_READ, handlers::accounts::list)
        .post("/accounts", ACCOUNTS_WRITE, handlers::accounts::create)
        .get("/accounts/summary", ACCOUNTS_READ, handlers::accounts::summary)
        .get("/accounts/:id", ACCOUNTS_READ, handlers::accounts::get)
        .put("/accounts/:id", ACCOUNTS_WRITE, handlers::accounts::update)
        .delete("/accounts/:id", ACCOUNTS_WRITE, handlers::accounts::delete)
        .put("/accounts/:id/balance", ACCOUNTS_WRITE, handlers::accounts::set_balance)
        .post("/accounts/:id/archive", ACCOUNTS_WRITE, handlers::accounts::archive)
        .post("/accounts/:id/unarchive", ACCOUNTS_WRITE, handlers::accounts::unarchive)

        // Investment accounts valued by units x market price
        .put("/accounts/:id/value-method", ACCOUNTS_WRITE, handlers::holdings::set_value_method)
        .get("/accounts/:id/holdings", ACCOUNTS_READ, handlers::holdings::list)
        .post("/accounts/:id/holdings", ACCOUNTS_WRITE, handlers::holdings::add)
        .post("/accounts/:id/holding-changes", ACCOUNTS_WRITE, handlers::holdings::change)
        .get("/accounts/:id/value-history", ACCOUNTS_READ, handlers::holdings::value_history)
        .post("/accounts/:id/prices/refresh", ACCOUNTS_WRITE, handlers::prices::refresh)
        .delete("/holdings/:id", ACCOUNTS_WRITE, handlers::holdings::remove)
        .put("/holdings/:id/price", ACCOUNTS_WRITE, handlers::holdings::set_price)
        .put("/holdings/:id/vests", ACCOUNTS_WRITE, handlers::vests::set_schedule)
        .get("/vests/due", ACCOUNTS_READ, handlers::vests::due)
        .post("/vests/:id/answer", ACCOUNTS_WRITE, handlers::vests::answer)
        // These two use up the user's lookups at the price source, so they need write
        .get("/instruments/search", ACCOUNTS_WRITE, handlers::prices::search)
        .get("/instruments/price", ACCOUNTS_WRITE, handlers::prices::price)
        .get("/instruments/value", ACCOUNTS_READ, handlers::prices::value)
        .get("/price-sources", ACCOUNTS_READ, handlers::prices::list_sources)
        .put("/price-sources/:source", ACCOUNTS_WRITE, handlers::prices::set_key)
        .delete("/price-sources/:source", ACCOUNTS_WRITE, handlers::prices::delete_key)

        // Budgets
        .get("/budgets", BUDGETS_READ, handlers::budgets::list)
        .post("/budgets", BUDGETS_WRITE, handlers::budgets::create)
        .get("/budgets/:id", BUDGETS_READ, handlers::budgets::get)
        .put("/budgets/:id", BUDGETS_WRITE, handlers::budgets::update)
        .delete("/budgets/:id", BUDGETS_WRITE, handlers::budgets::delete)
        .get("/budgets/:id/ranges", BUDGETS_READ, handlers::budgets::list_ranges)
        .post("/budgets/:id/ranges", BUDGETS_WRITE, handlers::budgets::add_range)
        .put("/budgets/:id/ranges/:range_id", BUDGETS_WRITE, handlers::budgets::update_range)
        .delete("/budgets/:id/ranges/:range_id", BUDGETS_WRITE, handlers::budgets::delete_range)

        // Categories
        .get("/categories", CATEGORIES_READ, handlers::categories::list)
        .post("/categories", CATEGORIES_WRITE, handlers::categories::create)
        .put("/categories/:id", CATEGORIES_WRITE, handlers::categories::update)
        .delete("/categories/:id", CATEGORIES_WRITE, handlers::categories::delete)

        // People and debts
        .get("/people", PEOPLE_READ, handlers::people::list)
        .post("/people", PEOPLE_WRITE, handlers::people::create)
        // Reads the balances on Splitwise and SplitPro; never writes there
        .get("/people/balance-checks", PEOPLE_READ, handlers::people::list_balance_checks)
        .get("/people/:id/balance-check", COMPARE_BALANCE, handlers::people::get_balance_check)
        .get("/people/:id", PEOPLE_READ, handlers::people::get)
        .put("/people/:id", PEOPLE_WRITE, handlers::people::update)
        .delete("/people/:id", PEOPLE_WRITE, handlers::people::delete)
        .get("/people/:id/debts", PEOPLE_READ, handlers::people::get_debts)
        .get("/people/:id/split-config", PEOPLE_READ, handlers::people::get_split_config)
        .put("/people/:id/split-config", PEOPLE_WRITE, handlers::people::set_split_config)
        .delete("/people/:id/split-config", PEOPLE_WRITE, handlers::people::delete_split_config)

        // Split groups.
        //
        // Reuses the People permission rather than adding a SplitGroups resource. A new
        // resource type would mean edits in four places (the enum, the ApiKeyScopes
        // struct, has_permission, and the "at least one scope" guard in
        // api_key_service) and, because scopes are stored as JSONB per key, every
        // EXISTING api key would silently lack the new scope and start getting 403s.
        // A split group is made of the same people the People scope already governs.
        .get("/split-groups", PEOPLE_READ, handlers::split_groups::list)
        .post("/split-groups", PEOPLE_WRITE, handlers::split_groups::create)
        .post("/split-groups/import", PEOPLE_WRITE, handlers::split_groups::import)
        .get("/split-groups/:id", PEOPLE_READ, handlers::split_groups::get)
        .put("/split-groups/:id", PEOPLE_WRITE, handlers::split_groups::update)
        .delete("/split-groups/:id", PEOPLE_WRITE, handlers::split_groups::delete)
        .put("/split-groups/:id/members", PEOPLE_WRITE, handlers::split_groups::set_members)
        .post("/split-groups/:id/provider-group", PEOPLE_WRITE, handlers::split_groups::create_provider_group)
        .get("/split-groups/:id/config", PEOPLE_READ, handlers::split_groups::get_config)
        .put("/split-groups/:id/config", PEOPLE_WRITE, handlers::split_groups::set_config)
        .delete("/split-groups/:id/config", PEOPLE_WRITE, handlers::split_groups::delete_config)

        // The expenses a split may already be on. Reads the providers; never writes there
        .post("/split-matches", MATCH_SPLITS, handlers::split_matches::preview)

        // Splits that wait for the user to say what to do on a provider
        .get("/split-links", MATCH_SPLITS, handlers::split_links::list)
        .get("/split-links/matches", MATCH_SPLITS, handlers::split_links::matches)
        .post("/split-links/resolve", TRANSACTIONS_WRITE, handlers::split_links::resolve)

        // Split sync of single transactions
        .get("/splits/:id/sync-status", TRANSACTIONS_READ, handlers::split_sync::get_sync_status)
        .post("/splits/:id/retry-sync", TRANSACTIONS_WRITE, handlers::split_sync::retry_sync)
        .post("/transactions/:id/sync-split", TRANSACTIONS_WRITE, handlers::split_sync::sync_split)
        .post("/transactions/:id/resolve-split-mismatch", TRANSACTIONS_WRITE, handlers::split_sync::resolve_split_mismatch)

        // Split providers. Fetching an auth URL starts a connection, so it needs write.
        .get("/integrations/splitwise/auth-url", PEOPLE_WRITE, handlers::splitwise_integration::get_auth_url)
        .get("/integrations/splitwise/callback", Public, handlers::splitwise_integration::oauth_callback)
        .get("/integrations/splitwise/friends", PEOPLE_READ, handlers::splitwise_integration::list_splitwise_friends)
        // Creates a "paid by others" debt transaction from the expense
        .post("/integrations/splitwise/sync-external-expense", TRANSACTIONS_WRITE, handlers::split_sync::sync_external_expense)
        .post("/integrations/splitpro/connect", PEOPLE_WRITE, handlers::splitpro_integration::connect_splitpro)
        .get("/integrations/splitpro/friends", PEOPLE_READ, handlers::splitpro_integration::list_splitpro_friends)
        .get("/integrations/providers", PEOPLE_READ, handlers::split_providers::list_providers)
        .delete("/integrations/providers/:id", PEOPLE_WRITE, handlers::split_providers::disconnect_provider)
        .get("/integrations/providers/:id/friends", PEOPLE_READ, handlers::split_providers::get_provider_friends)
        .get("/integrations/providers/:id/groups", PEOPLE_READ, handlers::split_groups::get_provider_groups)

        // Investment providers and portfolio sync
        .get("/investment-providers", ACCOUNTS_READ, handlers::investment_providers::list_providers)
        .post("/investment-providers", ACCOUNTS_WRITE, handlers::investment_providers::connect_provider)
        .delete("/investment-providers/:id", ACCOUNTS_WRITE, handlers::investment_providers::disconnect_provider)
        .post("/investment-providers/zerodha/sign-in", ACCOUNTS_WRITE, handlers::investment_providers::zerodha_sign_in)
        .get("/investment-providers/zerodha/callback", Public, handlers::investment_providers::zerodha_callback)
        .post("/portfolio-sync", ACCOUNTS_WRITE, handlers::portfolio_sync::start_portfolio_sync)
        .get("/portfolio-sync/:job_id", ACCOUNTS_READ, handlers::portfolio_sync::get_portfolio_sync)
        .post("/portfolio-sync/:job_id/retry", ACCOUNTS_WRITE, handlers::portfolio_sync::retry_portfolio_sync)

        // Bank providers (Open Banking). A sync job holds transactions, so reading and
        // importing it are Transactions permissions.
        .get("/bank-providers", ACCOUNTS_READ, handlers::bank_providers::list_bank_providers)
        .get("/bank-providers/truelayer/auth-url", ACCOUNTS_WRITE, handlers::bank_providers::get_truelayer_auth_url)
        .get("/bank-providers/truelayer/callback", Public, handlers::bank_providers::truelayer_oauth_callback)
        .get("/bank-providers/sync/:job_id", TRANSACTIONS_READ, handlers::bank_providers::get_sync_job)
        .get("/bank-providers/sync/:job_id/matches", TRANSACTIONS_READ, handlers::bank_providers::get_sync_matches)
        .post("/bank-providers/sync/:job_id/import", TRANSACTIONS_WRITE, handlers::bank_providers::import_transactions)
        .post("/bank-providers/sync/:job_id/imports", TRANSACTIONS_WRITE, handlers::bank_imports::start_import)
        .post("/bank-providers/imports/:job_id/retry", TRANSACTIONS_WRITE, handlers::bank_imports::retry_import)
        .delete("/bank-providers/:id", ACCOUNTS_WRITE, handlers::bank_providers::disconnect_bank_provider)
        .post("/bank-providers/:id/sync", ACCOUNTS_WRITE, handlers::bank_providers::start_sync)
        .get("/bank-providers/:id/balance", ACCOUNTS_READ, handlers::bank_providers::get_balance)
        .get("/bank-providers/:id/accounts", ACCOUNTS_READ, handlers::bank_providers::list_external_accounts)
        .put("/bank-providers/:id/link-account", ACCOUNTS_WRITE, handlers::bank_providers::link_external_account)
}

/// Serves the built frontend with an SPA fallback.
///
/// - Existing files under `static_dir` are served as-is.
/// - Unmatched `/api` paths get a JSON 404 instead of the HTML shell, whatever the method.
/// - Missing files that look like assets (`/assets/...`, or a last path segment with an
///   extension) get a plain 404, so a stale bundle reference fails loudly.
/// - Every other path is a client-side route and gets `index.html` with 200.
///
/// `ServeDir::not_found_service` forces the status to 404 even for the index fallback
/// (tower-http 0.5), which is what broke deep links in #122. `fallback` keeps the inner
/// service's status, so the branching happens in the fallback service below.
fn frontend_service(
    static_dir: PathBuf,
) -> ServeDir<
    impl tower::Service<Request, Response = Response, Error = Infallible, Future: Send>
    + Clone
    + Send
    + 'static,
> {
    let index = ServeFile::new(static_dir.join("index.html"));

    let spa_fallback = service_fn(move |req: Request| {
        let index = index.clone();
        async move {
            let path = req.uri().path();
            if is_api_path(path) {
                return Ok(ApiError::NotFound("API route not found".to_string()).into_response());
            }
            if is_asset_path(path) {
                return Ok(StatusCode::NOT_FOUND.into_response());
            }
            let response = index.oneshot(req).await?;
            Ok::<_, Infallible>(response.into_response())
        }
    });

    ServeDir::new(static_dir)
        .append_index_html_on_directories(true)
        // Without this a POST to an API path that does not exist gets 405, not 404 (#347).
        .call_fallback_on_method_not_allowed(true)
        .fallback(spa_fallback)
}

fn is_api_path(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/")
}

fn is_asset_path(path: &str) -> bool {
    path.starts_with("/assets/")
        || path
            .rsplit('/')
            .next()
            .is_some_and(|segment| segment.contains('.'))
}
