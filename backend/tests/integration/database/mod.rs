// Database integration tests
//
// These tests validate database operations including:
// - Connection pooling
// - Custom type serialization/deserialization
// - CRUD operations
// - Relationships between models
// - Transaction handling
// - Async/sync bridge pattern
// - API key CRUD operations

#[path = "../common/mod.rs"]
mod common;

mod test_api_key_crud;
mod test_async_bridge;
mod test_background_jobs;
mod test_bank_reauth;
mod test_bank_reconnect;
mod test_bank_sync_range;
mod test_budget_period;
mod test_cleanup;
mod test_connection;
mod test_cron_utils;
mod test_custom_types;
mod test_dashboard_month;
mod test_drift_classify;
mod test_encryption;
mod test_relationships;
mod test_transactions;
mod test_user_crud;
mod test_v2_backend;
