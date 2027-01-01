//! # Master of Coin Backend
//!
//! A comprehensive personal finance management API built with Axum and Diesel.
//!
//! ## Features
//!
//! - **User Authentication**: JWT-based authentication with Argon2 password hashing
//! - **Multi-Account Management**: Support for multiple accounts with different types and currencies
//! - **Transaction Tracking**: Income, expenses, and transfers with optional splits for shared expenses
//! - **Budget Management**: Flexible budgets with date ranges and category/account filters
//! - **Debt Tracking**: Track shared expenses and who owes whom, per currency
//! - **Analytics Dashboard**: Net worth calculation, spending trends, and category breakdowns
//!
//! ## Architecture
//!
//! The application follows a layered architecture:
//!
//! - **Handlers** ([`handlers`]): HTTP request/response handling with Axum
//! - **Services** ([`services`]): Business logic and validation
//! - **Repositories** ([`repositories`]): Data access layer with Diesel ORM
//! - **Models** ([`models`]): Data structures and DTOs with validation
//! - **Middleware** ([`middleware`]): Authentication, CORS, and logging
//!
//! ## Database
//!
//! Uses PostgreSQL with Diesel ORM for type-safe queries and compile-time guarantees.
//! All database operations use connection pooling via r2d2 and are executed in
//! blocking tasks to work with Axum's async runtime.

// Core modules
pub mod config;
pub mod db;
pub mod models;
pub mod schema;
pub mod types;
pub mod version;

// API and routing
pub mod api;

// Authentication and authorization
pub mod auth;

// Error handling
pub mod errors;

// Business logic
pub mod repositories;
pub mod services;

// Utilities and middleware
pub mod handlers;
pub mod middleware;
pub mod utils;

// Re-exports for convenience
pub use config::Config;
pub use errors::{ApiError, ApiResult};

// Database connection pool type
use diesel::PgConnection;
use diesel::r2d2::{self, ConnectionManager};
use std::{path::PathBuf, sync::Arc};

use services::bank_provider::{BankProviders, all_bank_providers};
use services::exchange_rate_service::{ExchangeRateProvider, LiveExchangeRateProvider};
use services::external_writes::ExternalWriteMode;
use services::http_clients::{ProviderClients, build_client};
use services::investment_provider::{InvestmentProviders, all_investment_providers};
use services::price_source::{PriceSources, all_price_sources};
use services::split_provider::all_providers;
use services::split_sync_service::SplitSyncService;
use services::zerodha::Kite;

/// Database connection pool type alias
pub type DbPool = r2d2::Pool<ConnectionManager<PgConnection>>;

/// Application state shared across handlers
#[derive(Clone)]
pub struct AppState {
    /// Database connection pool
    pub db: DbPool,
    /// Application configuration
    pub config: Config,
    /// Split sync service for syncing transaction splits to external providers
    pub split_sync: Option<SplitSyncService>,
    /// Exchange rate provider (shared singleton for effective caching)
    pub exchange_rate_provider: Arc<dyn ExchangeRateProvider>,
    /// HTTP clients for calling providers directly, shared so requests reuse connections
    pub provider_clients: ProviderClients,
    /// Configured bank providers
    pub bank_providers: Arc<BankProviders>,
    /// Brokerage providers
    pub investment_providers: Arc<InvestmentProviders>,
    /// Market price sources, in the order they are tried
    pub price_sources: Arc<PriceSources>,
    /// Zerodha, which the user signs in to every time its units are read
    pub zerodha: Arc<Kite>,
    /// The program that reads uploaded PDFs: this one, started again for each file (#444)
    pub statement_reader: PathBuf,
    /// How this request may write outside Master of Coin (#114)
    pub external_writes: ExternalWriteMode,
}

impl AppState {
    /// Create a new AppState instance with the live exchange rate provider (production).
    pub fn new(db: DbPool, config: Config) -> Self {
        // Create the live exchange rate provider as a shared singleton
        let exchange_rate_provider: Arc<dyn ExchangeRateProvider> = Arc::new(
            LiveExchangeRateProvider::new(build_client())
                .expect("Failed to create exchange rate provider"),
        );

        Self::with_exchange_provider(db, config, exchange_rate_provider)
    }

    /// Create a new AppState with a custom exchange rate provider (for testing).
    pub fn with_exchange_provider(
        db: DbPool,
        config: Config,
        exchange_rate_provider: Arc<dyn ExchangeRateProvider>,
    ) -> Self {
        let provider_clients = ProviderClients::build();
        let split_sync = Some(SplitSyncService::with_providers(
            db.clone(),
            all_providers(&provider_clients),
        ));
        let bank_providers = Arc::new(all_bank_providers(&provider_clients));
        let investment_providers = Arc::new(all_investment_providers(&provider_clients));
        let price_sources = Arc::new(all_price_sources(&provider_clients));
        let zerodha = Arc::new(Kite::new(provider_clients.zerodha.clone()));

        Self {
            db,
            config,
            split_sync,
            exchange_rate_provider,
            provider_clients,
            bank_providers,
            investment_providers,
            price_sources,
            zerodha,
            // Without a path of its own the server still runs. It just can't read PDFs.
            statement_reader: std::env::current_exe().unwrap_or_default(),
            external_writes: ExternalWriteMode::default(),
        }
    }
}
