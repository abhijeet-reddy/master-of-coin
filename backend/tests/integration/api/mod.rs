//! API integration tests
//!
//! This module contains integration tests for all API endpoints including:
//! - Authentication endpoints (test_auth)
//! - API key management endpoints (test_api_keys)
//! - Account management endpoints
//! - Transaction endpoints
//! - Budget endpoints
//! - Category endpoints
//! - People endpoints
//! - Dashboard endpoints
//! - Split provider integration endpoints (test_split_providers)
//! - Split sync status endpoints (test_split_sync)

#[path = "../common/mod.rs"]
mod common;

mod test_accounts;
mod test_accounts_summary;
mod test_api_keys;
mod test_atomic_writes;
mod test_auth;
mod test_bank_data_log;
mod test_bank_import_job;
mod test_bank_links;
mod test_bank_providers;
mod test_bank_reconnect_log;
mod test_bank_token_log;
mod test_budget_spending;
mod test_budgets;
mod test_bulk_sync;
mod test_categories;
mod test_category_parts;
mod test_csv_import;
mod test_csv_layouts;
mod test_currency_conversion;
mod test_dashboard;
mod test_debt_accounts;
mod test_debt_transactions;
mod test_debts;
mod test_drift_detection;
mod test_drift_ignore;
mod test_duplicate_detection;
mod test_exchange_rates;
mod test_harness;
mod test_http_clients;
mod test_import_api;
mod test_import_service;
mod test_import_transfers;
mod test_jobs;
mod test_payments;
mod test_pending_payments;
mod test_people;
mod test_price_sources;
mod test_route_policies;
mod test_schedules;
mod test_scope_enforcement;
mod test_soft_delete;
mod test_spa_fallback;
mod test_split_groups;
mod test_split_providers;
mod test_split_sync;
mod test_split_vector;
mod test_splitwise_date_format;
mod test_splitwise_debt_sync;
mod test_statements;
mod test_trading212_accounts;
mod test_transaction_idempotency;
mod test_transaction_rules;
mod test_transactions;
mod test_transfers;
mod test_unit_accounts;
mod test_v2_accounts;
mod test_v2_analytics;
mod test_v2_budgets;
mod test_v2_jobs;
mod test_v2_profile_preferences;
mod test_v2_transactions;
mod test_vests;
mod test_zerodha;
mod v2_helpers;
