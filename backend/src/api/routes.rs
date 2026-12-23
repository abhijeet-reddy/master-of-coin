//! API routing configuration.
//!
//! This module defines all HTTP routes for the application, organized into
//! public and protected route groups.
//!
//! ## Route Structure
//!
//! All routes are prefixed with `/api/v1`:
//!
//! ### Public Routes (No Authentication)
//! - `POST /api/v1/auth/register` - User registration
//! - `POST /api/v1/auth/login` - User login
//! - `GET /api/v1/integrations/splitwise/callback` - Handle Splitwise OAuth callback (user identified via encrypted state)
//!
//! ### Protected Routes (Authentication Required)
//! - `GET /api/v1/auth/me` - Get current user
//! - `GET /api/v1/dashboard` - Dashboard summary
//! - `/api/v1/transactions/*` - Transaction management
//! - `/api/v1/accounts/*` - Account management
//! - `/api/v1/budgets/*` - Budget management
//! - `/api/v1/people/*` - People and debt management
//! - `/api/v1/categories/*` - Category management
//! - `/api/v1/api-keys/*` - API key management
//! - `/api/v1/integrations/*` - Split provider integrations
//!
//! ### Integration Routes (Authentication Required)
//! - `GET /api/v1/integrations/splitwise/auth-url` - Get Splitwise OAuth URL
//! - `GET /api/v1/integrations/splitwise/callback` - Handle Splitwise OAuth callback
//! - `GET /api/v1/integrations/splitwise/friends` - List Splitwise friends
//! - `GET /api/v1/integrations/providers` - List configured providers
//! - `DELETE /api/v1/integrations/providers/:id` - Disconnect a provider
//! - `GET /api/v1/integrations/providers/:id/friends` - Get provider friends
//!
//! ### Person Split Config Routes (Authentication Required)
//! - `PUT /api/v1/people/:id/split-config` - Set split provider config for person
//! - `GET /api/v1/people/:id/split-config` - Get split provider config for person
//! - `DELETE /api/v1/people/:id/split-config` - Delete split provider config for person
//!
//! ### Split Sync Routes (Authentication Required)
//! - `GET /api/v1/splits/:id/sync-status` - Get sync status for a split
//! - `POST /api/v1/splits/:id/retry-sync` - Retry a failed sync
//!
//! Protected routes automatically require a valid JWT token or API key in the
//! `Authorization: Bearer <token>` header.
//!
//! ## Scope Enforcement
//!
//! API keys are subject to scope-based authorization. Each route checks if the
//! API key has the required permission (read or write) for the resource type.
//! JWT tokens have full access to all resources.
use crate::{
    AppState,
    errors::ApiError,
    handlers,
    middleware::{auth::require_auth, scope::require_scope},
    models::{OperationType, ResourceType},
};
use axum::{
    Router,
    extract::Request,
    middleware,
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use http::StatusCode;
use std::{convert::Infallible, path::PathBuf};
use tower::{ServiceExt, service_fn};
use tower_http::services::{ServeDir, ServeFile};

/// Directory the production image copies the built frontend into.
const STATIC_DIR: &str = "/app/static";

/// Creates the main application router with all API routes.
///
/// This function sets up both public and protected routes, applies authentication
/// middleware to protected routes, and nests everything under the `/api/v1` prefix.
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
    let static_dir = static_dir.into();
    // Public routes (no authentication required)
    let auth_routes = Router::new()
        .route("/auth/register", post(handlers::auth::register))
        .route("/auth/login", post(handlers::auth::login))
        // Splitwise OAuth callback - must be public since it's a browser redirect from Splitwise
        // User identity is verified via encrypted state parameter
        .route(
            "/integrations/splitwise/callback",
            get(handlers::splitwise_integration::oauth_callback),
        )
        // TrueLayer OAuth callback - must be public since it's a browser redirect from TrueLayer
        // User identity is verified via encrypted state parameter (embeds user_id + account_id)
        .route(
            "/bank-providers/truelayer/callback",
            get(handlers::bank_providers::truelayer_oauth_callback),
        );

    // Protected routes (authentication required)
    let protected_routes = Router::new()
        // Auth routes (no scope check needed - always accessible)
        .route(
            "/auth/me",
            get(handlers::auth::get_current_user).patch(handlers::auth::update_current_user),
        )
        // Password change and preferences (session only: API keys get 403 in the handler)
        .route(
            "/auth/change-password",
            post(handlers::auth::change_password),
        )
        .route(
            "/preferences",
            get(handlers::preferences::get).put(handlers::preferences::update),
        )
        // Analytics series (derived from transactions: Transactions read scope)
        .route(
            "/analytics/net-worth-history",
            get(handlers::analytics::net_worth_history).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Read,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/analytics/monthly",
            get(handlers::analytics::monthly).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Read,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/analytics/spending-trend",
            get(handlers::analytics::spending_trend).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Read,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        // Dashboard (no scope check - read-only summary)
        .route("/dashboard", get(handlers::dashboard::get_summary))
        // Deployed build version (no scope check - authenticated read-only, issue #83)
        .route("/version", get(handlers::version::get))
        // Exchange rates (no scope check - read-only utility)
        .route(
            "/exchange-rates",
            get(handlers::exchange_rates::get_exchange_rates),
        )
        // Transactions - with scope enforcement
        .route(
            "/transactions",
            get(handlers::transactions::list).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Read,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/transactions",
            post(handlers::transactions::create).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/transactions/:id",
            get(handlers::transactions::get).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Read,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/transactions/:id",
            put(handlers::transactions::update).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/transactions/:id",
            delete(handlers::transactions::delete).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/transactions/:id/restore",
            post(handlers::transactions::restore).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        // Transfers (account-to-account)
        .route(
            "/transfers",
            post(handlers::transfers::create).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        // Convert an existing transaction into a transfer
        .route(
            "/transactions/:id/convert-to-transfer",
            post(handlers::transfers::convert_to_transfer).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        // Debt transactions (paid by others)
        .route(
            "/debt-transactions",
            post(handlers::debt_transactions::create).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/debt-transactions/:id/metadata",
            put(handlers::debt_transactions::update_metadata).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        // Jobs listing - all background jobs for current user
        .route(
            "/jobs/:id",
            get(handlers::jobs::get_job).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Read,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/jobs",
            get(handlers::jobs::list_jobs).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Read,
                    auth,
                    req,
                    next,
                )
            })),
        )
        // Drift detection - async job-based
        .route(
            "/drift-detection",
            post(handlers::drift_detection::start_drift_detection).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Read,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/drift-detection/:job_id",
            get(handlers::drift_detection::get_drift_detection).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Read,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/drift-detection/:job_id/retry",
            post(handlers::drift_detection::retry_drift_detection).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Read,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        // Bulk sync - async job-based
        .route(
            "/sync",
            post(handlers::bulk_sync::start_bulk_sync).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/sync/:job_id",
            get(handlers::bulk_sync::get_bulk_sync).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Read,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/sync/:job_id/retry",
            post(handlers::bulk_sync::retry_bulk_sync).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        // Schedules CRUD
        .route(
            "/schedules",
            post(handlers::schedules::create_schedule).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/schedules",
            get(handlers::schedules::list_schedules).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Read,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/schedules/:id/run",
            post(handlers::schedules::run_schedule).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/schedules/:id",
            get(handlers::schedules::get_schedule).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Read,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/schedules/:id",
            put(handlers::schedules::update_schedule).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/schedules/:id",
            delete(handlers::schedules::delete_schedule).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        // Bulk soft delete (max 500, one DB transaction)
        .route(
            "/transactions/bulk-delete",
            post(handlers::transactions::bulk_delete).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        // Bulk create transactions (general purpose)
        .route(
            "/transactions/bulk-create",
            post(handlers::transactions::bulk_create).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        // Import routes - CSV parsing
        .route(
            "/transactions/import/parse",
            post(handlers::import::parse_csv).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        // Accounts - with scope enforcement
        .route(
            "/accounts",
            get(handlers::accounts::list).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::Accounts, OperationType::Read, auth, req, next)
            })),
        )
        .route(
            "/accounts",
            post(handlers::accounts::create).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Accounts,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/accounts/:id",
            get(handlers::accounts::get).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::Accounts, OperationType::Read, auth, req, next)
            })),
        )
        .route(
            "/accounts/:id",
            put(handlers::accounts::update).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Accounts,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/accounts/:id",
            delete(handlers::accounts::delete).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Accounts,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/accounts/:id/balance",
            put(handlers::accounts::set_balance).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Accounts,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/accounts/:id/archive",
            post(handlers::accounts::archive).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Accounts,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/accounts/:id/unarchive",
            post(handlers::accounts::unarchive).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Accounts,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        // Budgets - with scope enforcement
        .route(
            "/budgets",
            get(handlers::budgets::list).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::Budgets, OperationType::Read, auth, req, next)
            })),
        )
        .route(
            "/budgets",
            post(handlers::budgets::create).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::Budgets, OperationType::Write, auth, req, next)
            })),
        )
        .route(
            "/budgets/:id",
            get(handlers::budgets::get).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::Budgets, OperationType::Read, auth, req, next)
            })),
        )
        .route(
            "/budgets/:id",
            put(handlers::budgets::update).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::Budgets, OperationType::Write, auth, req, next)
            })),
        )
        .route(
            "/budgets/:id",
            delete(handlers::budgets::delete).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::Budgets, OperationType::Write, auth, req, next)
            })),
        )
        .route(
            "/budgets/:id/ranges",
            post(handlers::budgets::add_range).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::Budgets, OperationType::Write, auth, req, next)
            })),
        )
        .route(
            "/budgets/:id/ranges",
            get(handlers::budgets::list_ranges).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::Budgets, OperationType::Read, auth, req, next)
            })),
        )
        .route(
            "/budgets/:id/ranges/:range_id",
            put(handlers::budgets::update_range).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::Budgets, OperationType::Write, auth, req, next)
            })),
        )
        .route(
            "/budgets/:id/ranges/:range_id",
            delete(handlers::budgets::delete_range).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(ResourceType::Budgets, OperationType::Write, auth, req, next)
                },
            )),
        )
        // People - with scope enforcement
        .route(
            "/people",
            get(handlers::people::list).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Read, auth, req, next)
            })),
        )
        .route(
            "/people",
            post(handlers::people::create).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Write, auth, req, next)
            })),
        )
        .route(
            "/people/:id",
            get(handlers::people::get).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Read, auth, req, next)
            })),
        )
        .route(
            "/people/:id",
            put(handlers::people::update).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Write, auth, req, next)
            })),
        )
        .route(
            "/people/:id",
            delete(handlers::people::delete).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Write, auth, req, next)
            })),
        )
        .route(
            "/people/:id/debts",
            get(handlers::people::get_debts).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Read, auth, req, next)
            })),
        )
        .route(
            "/people/:id/settle",
            post(handlers::people::settle_debt).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Write, auth, req, next)
            })),
        )
        // Split groups - with scope enforcement.
        //
        // Reuses ResourceType::People rather than adding a SplitGroups resource. A new
        // resource type would mean edits in four places (the enum, the ApiKeyScopes
        // struct, has_permission, and the "at least one scope" guard in
        // api_key_service) and, because scopes are stored as JSONB per key, every
        // EXISTING api key would silently lack the new scope and start getting 403s.
        // A split group is made of the same people the People scope already governs.
        .route(
            "/split-groups",
            get(handlers::split_groups::list).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Read, auth, req, next)
            })),
        )
        .route(
            "/split-groups",
            post(handlers::split_groups::create).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Write, auth, req, next)
            })),
        )
        .route(
            "/split-groups/:id",
            get(handlers::split_groups::get).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Read, auth, req, next)
            })),
        )
        .route(
            "/split-groups/:id",
            put(handlers::split_groups::update).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Write, auth, req, next)
            })),
        )
        .route(
            "/split-groups/:id",
            delete(handlers::split_groups::delete).layer(middleware::from_fn(|auth, req, next| {
                require_scope(ResourceType::People, OperationType::Write, auth, req, next)
            })),
        )
        .route(
            "/split-groups/:id/members",
            put(handlers::split_groups::set_members).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(ResourceType::People, OperationType::Write, auth, req, next)
                },
            )),
        )
        .route(
            "/split-groups/:id/config",
            get(handlers::split_groups::get_config).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(ResourceType::People, OperationType::Read, auth, req, next)
                },
            )),
        )
        .route(
            "/split-groups/:id/config",
            put(handlers::split_groups::set_config).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(ResourceType::People, OperationType::Write, auth, req, next)
                },
            )),
        )
        .route(
            "/split-groups/:id/config",
            delete(handlers::split_groups::delete_config).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(ResourceType::People, OperationType::Write, auth, req, next)
                },
            )),
        )
        // Person split config routes - with scope enforcement (uses People scope)
        .route(
            "/people/:id/split-config",
            get(handlers::people::get_split_config).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(ResourceType::People, OperationType::Read, auth, req, next)
                },
            )),
        )
        .route(
            "/people/:id/split-config",
            put(handlers::people::set_split_config).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(ResourceType::People, OperationType::Write, auth, req, next)
                },
            )),
        )
        .route(
            "/people/:id/split-config",
            delete(handlers::people::delete_split_config).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(ResourceType::People, OperationType::Write, auth, req, next)
                },
            )),
        )
        // Categories - with scope enforcement
        .route(
            "/categories",
            get(handlers::categories::list).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Categories,
                    OperationType::Read,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/categories",
            post(handlers::categories::create).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Categories,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/categories/:id",
            put(handlers::categories::update).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Categories,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/categories/:id",
            delete(handlers::categories::delete).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Categories,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        // Split sync status - with scope enforcement (uses Transactions scope)
        .route(
            "/splits/:id/sync-status",
            get(handlers::split_sync::get_sync_status).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Read,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/splits/:id/retry-sync",
            post(handlers::split_sync::retry_sync).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        // Transaction split sync (single entry point)
        .route(
            "/transactions/:id/sync-split",
            post(handlers::split_sync::sync_split).layer(middleware::from_fn(|auth, req, next| {
                require_scope(
                    ResourceType::Transactions,
                    OperationType::Write,
                    auth,
                    req,
                    next,
                )
            })),
        )
        .route(
            "/transactions/:id/resolve-split-mismatch",
            post(handlers::split_sync::resolve_split_mismatch).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Transactions,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        // Splitwise OAuth integration routes (no scope check - always accessible)
        // Note: callback route is in public routes (auth_routes) since it's a browser redirect
        .route(
            "/integrations/splitwise/auth-url",
            get(handlers::splitwise_integration::get_auth_url),
        )
        .route(
            "/integrations/splitwise/friends",
            get(handlers::splitwise_integration::list_splitwise_friends),
        )
        // Sync an external Splitwise expense as a "paid by others" debt transaction
        .route(
            "/integrations/splitwise/sync-external-expense",
            post(handlers::split_sync::sync_external_expense),
        )
        // SplitPro integration routes (no scope check - always accessible)
        .route(
            "/integrations/splitpro/connect",
            post(handlers::splitpro_integration::connect_splitpro),
        )
        .route(
            "/integrations/splitpro/friends",
            get(handlers::splitpro_integration::list_splitpro_friends),
        )
        // Provider management routes (no scope check - always accessible)
        .route(
            "/integrations/providers",
            get(handlers::split_providers::list_providers),
        )
        .route(
            "/integrations/providers/:id",
            delete(handlers::split_providers::disconnect_provider),
        )
        .route(
            "/integrations/providers/:id/friends",
            get(handlers::split_providers::get_provider_friends),
        )
        // Lists every group on the provider with every member's name, so it carries the
        // same People-read scope as the split-group routes it serves (#113). The sibling
        // routes above keep their existing scope-free behaviour.
        .route(
            "/integrations/providers/:id/groups",
            get(handlers::split_groups::get_provider_groups).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(ResourceType::People, OperationType::Read, auth, req, next)
                },
            )),
        )
        // Investment providers - with scope enforcement (uses Accounts scope)
        .route(
            "/investment-providers",
            post(handlers::investment_providers::connect_provider).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Accounts,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/investment-providers",
            get(handlers::investment_providers::list_providers).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(ResourceType::Accounts, OperationType::Read, auth, req, next)
                },
            )),
        )
        .route(
            "/investment-providers/:id",
            delete(handlers::investment_providers::disconnect_provider).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Accounts,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        // Bank providers - Open Banking integrations (no scope check - always accessible)
        .route(
            "/bank-providers",
            get(handlers::bank_providers::list_bank_providers),
        )
        .route(
            "/bank-providers/truelayer/auth-url",
            get(handlers::bank_providers::get_truelayer_auth_url),
        )
        .route(
            "/bank-providers/sync/:job_id",
            get(handlers::bank_providers::get_sync_job),
        )
        .route(
            "/bank-providers/sync/:job_id/import",
            post(handlers::bank_providers::import_transactions),
        )
        .route(
            "/bank-providers/:id",
            delete(handlers::bank_providers::disconnect_bank_provider),
        )
        .route(
            "/bank-providers/:id/sync",
            post(handlers::bank_providers::start_sync),
        )
        .route(
            "/bank-providers/:id/balance",
            get(handlers::bank_providers::get_balance),
        )
        .route(
            "/bank-providers/:id/accounts",
            get(handlers::bank_providers::list_external_accounts),
        )
        .route(
            "/bank-providers/:id/link-account",
            put(handlers::bank_providers::link_external_account),
        )
        // Portfolio sync - async job-based (uses Accounts scope)
        .route(
            "/portfolio-sync",
            post(handlers::portfolio_sync::start_portfolio_sync).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Accounts,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        .route(
            "/portfolio-sync/:job_id",
            get(handlers::portfolio_sync::get_portfolio_sync).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(ResourceType::Accounts, OperationType::Read, auth, req, next)
                },
            )),
        )
        .route(
            "/portfolio-sync/:job_id/retry",
            post(handlers::portfolio_sync::retry_portfolio_sync).layer(middleware::from_fn(
                |auth, req, next| {
                    require_scope(
                        ResourceType::Accounts,
                        OperationType::Write,
                        auth,
                        req,
                        next,
                    )
                },
            )),
        )
        // API Keys - no scope enforcement (always accessible to authenticated users)
        // API keys cannot manage other API keys via API key authentication
        .route(
            "/api-keys",
            get(handlers::api_keys::list).post(handlers::api_keys::create),
        )
        .route(
            "/api-keys/:id",
            get(handlers::api_keys::get)
                .patch(handlers::api_keys::update)
                .delete(handlers::api_keys::revoke),
        )
        // Apply authentication middleware to all protected routes
        .layer(middleware::from_fn_with_state(
            state.db.clone(),
            require_auth,
        ));

    // API routes under /api/v1 prefix
    let api_routes = Router::new()
        .nest("/api/v1", auth_routes.merge(protected_routes))
        .with_state(state.clone());

    // Health check route (no auth, outside /api/v1 prefix — used by Docker/load balancers)
    let health_route = Router::new()
        .route("/health", get(handlers::health::check))
        .with_state(state.clone());

    // Combine API routes, health check, and static file serving.
    // API routes and health check take precedence; everything else goes to the frontend.
    Router::new()
        .merge(api_routes)
        .merge(health_route)
        .fallback_service(frontend_service(static_dir))
}

/// Serves the built frontend with an SPA fallback.
///
/// - Existing files under `static_dir` are served as-is.
/// - Unmatched `/api` paths get a JSON 404 instead of the HTML shell.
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
