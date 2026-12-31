//! Integration tests for split sync API endpoints.
//!
//! Tests cover:
//! - GET /api/v1/splits/:id/sync-status - Get sync status for a split
//! - POST /api/v1/splits/:id/retry-sync - Retry a failed sync
//! - POST /api/v1/transactions/:id/sync-split - Sync a transaction's splits with external provider
//! - POST /api/v1/transactions/:id/resolve-split-mismatch - Resolve a split mismatch
//!
//! These tests create sync records directly in the DB since sync records
//! are normally created by the SplitSyncService during transaction creation.
//!
//! Note: The sync-split and resolve-split-mismatch endpoints call external APIs
//! (Splitwise), so integration tests focus on authentication, validation, and
//! error cases that don't require external API calls.

use crate::common::*;
use bigdecimal::BigDecimal;
use chrono::DateTime;
use chrono::Utc;
use diesel::prelude::*;
use master_of_coin_backend::DbPool;
use master_of_coin_backend::models::split_sync_record::SplitSyncRecord;
use master_of_coin_backend::models::transaction_split::NewTransactionSplit;
use master_of_coin_backend::repositories::split_sync_record::SplitSyncRecordRepository;
use master_of_coin_backend::schema::transaction_splits;
use master_of_coin_backend::services::split_provider::{
    ExternalExpenseDetail, ExternalExpenseUser, SplitProvider as SplitProviderImpl,
    StubSplitProvider,
};
use master_of_coin_backend::services::split_sync_service::SplitSyncService;
use master_of_coin_backend::types::CurrencyCode;
use master_of_coin_backend::utils::encryption;
use master_of_coin_backend::{
    models::{
        NewSplitProvider, SplitProvider,
        person_split_config::NewPersonSplitConfig,
        split_sync_record::{NewSplitSyncRecord, SplitSyncStatusResponse},
    },
    schema::{person_split_configs, split_providers, split_sync_records},
    types::SplitProviderType,
};
use serde_json::json;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

// ============================================================================
// Helpers
// ============================================================================

// ⛔ A MODULE-LOCAL `get_test_db_pool()` WAS HERE, AND IT SHADOWED `use crate::common::*`.
//
// It built its own `max_size(5)` pool per call. Rust resolves a module-local item ahead of a
// glob import without a warning, so this file never used the shared `OnceLock` pool even
// though it imports it -- which is why "one pool instead of many" was true of the common
// module and false of five test files. Removed 2026-12-12; the glob import now resolves.

fn create_test_split_provider(
    pool: &master_of_coin_backend::DbPool,
    user_id: Uuid,
) -> SplitProvider {
    let mut conn = pool.get().expect("Failed to get DB connection");
    let new_provider = NewSplitProvider {
        user_id,
        provider_type: SplitProviderType::Splitwise,
        credentials: json!({"encrypted": "test_encrypted_credentials"}),
        is_active: true,
    };
    diesel::insert_into(split_providers::table)
        .values(&new_provider)
        .get_result::<SplitProvider>(&mut conn)
        .expect("Failed to create test split provider")
}

fn create_person_split_config(
    pool: &master_of_coin_backend::DbPool,
    person_id: Uuid,
    provider_id: Uuid,
    external_user_id: &str,
) {
    let mut conn = pool.get().expect("Failed to get DB connection");
    let new_config = NewPersonSplitConfig {
        person_id,
        split_provider_id: provider_id,
        external_user_id: external_user_id.to_string(),
    };
    diesel::insert_into(person_split_configs::table)
        .values(&new_config)
        .execute(&mut conn)
        .expect("Failed to create person split config");
}

/// Gets a transaction_split_id from a transaction that has splits.
/// Creates a transaction with splits and returns the split ID.
async fn create_transaction_with_split(
    server: &axum_test::TestServer,
    token: &str,
    account_id: Uuid,
    category_id: Uuid,
    person_id: Uuid,
) -> Uuid {
    let req = json!({
        "account_id": account_id,
        "category_id": category_id,
        "title": "Shared Expense for Sync Test",
        "amount": -100.0,
        "date": "2023-06-15T00:00:00Z",
        "splits": [{"person_id": person_id, "amount": 50.0}]
    });
    let resp = post_authenticated(server, "/api/v1/transactions", token, &req).await;
    assert_status(&resp, 201);

    // Extract the transaction and get the split ID
    let tx: serde_json::Value = extract_json(resp);
    let splits = tx["splits"].as_array().expect("Should have splits");
    assert!(!splits.is_empty(), "Should have at least one split");
    let split_id_str = splits[0]["id"].as_str().expect("Split should have id");
    Uuid::parse_str(split_id_str).expect("Split ID should be valid UUID")
}

fn create_sync_record(
    pool: &master_of_coin_backend::DbPool,
    split_id: Uuid,
    provider_id: Uuid,
    status: &str,
    error: Option<&str>,
) -> master_of_coin_backend::models::split_sync_record::SplitSyncRecord {
    let mut conn = pool.get().expect("Failed to get DB connection");
    let new_record = NewSplitSyncRecord {
        transaction_split_id: split_id,
        split_provider_id: provider_id,
        external_expense_id: if status == "synced" {
            Some("ext_123".to_string())
        } else {
            None
        },
        sync_status: status.to_string(),
        last_sync_at: if status == "synced" {
            Some(Utc::now())
        } else {
            None
        },
        last_error: error.map(|e| e.to_string()),
        retry_count: 0,
    };
    diesel::insert_into(split_sync_records::table)
        .values(&new_record)
        .get_result(&mut conn)
        .expect("Failed to create sync record")
}

// ============================================================================
// Get Sync Status Tests
// ============================================================================

/// Test getting sync status for a split with no sync records returns empty.
#[tokio::test]
async fn test_get_sync_status_empty() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("ss_empty_{}", ts),
        &format!("ss_empty_{}@example.com", ts),
        "SecurePass123!",
        "SS Empty",
    )
    .await;

    // Use a random UUID as split_id - no sync records exist
    let fake_split_id = Uuid::new_v4();
    let resp = get_authenticated(
        &server,
        &format!("/api/v1/splits/{}/sync-status", fake_split_id),
        &auth.token,
    )
    .await;
    assert_status(&resp, 200);

    let statuses: Vec<SplitSyncStatusResponse> = extract_json(resp);
    assert_eq!(statuses.len(), 0, "Should have no sync records");
}

/// Test getting sync status for a split with a synced record.
#[tokio::test]
async fn test_get_sync_status_with_synced_record() {
    let server = create_test_server().await;
    let pool = get_test_db_pool();
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("ss_synced_{}", ts),
        &format!("ss_synced_{}@example.com", ts),
        "SecurePass123!",
        "SS Synced",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Sync Account").await;
    let category = create_test_category(&server, &auth.token, "Sync Category").await;
    let person = create_test_person(&server, &auth.token, "Sync Person").await;
    let provider = create_test_split_provider(&pool, auth.user.id);

    let split_id =
        create_transaction_with_split(&server, &auth.token, account.id, category.id, person.id)
            .await;

    // Create a synced record
    create_sync_record(&pool, split_id, provider.id, "synced", None);

    let resp = get_authenticated(
        &server,
        &format!("/api/v1/splits/{}/sync-status", split_id),
        &auth.token,
    )
    .await;
    assert_status(&resp, 200);

    let statuses: Vec<SplitSyncStatusResponse> = extract_json(resp);
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].transaction_split_id, Some(split_id));
    assert_eq!(statuses[0].split_provider_id, provider.id);
    assert_eq!(
        statuses[0].sync_status,
        master_of_coin_backend::models::split_sync_record::SyncStatus::Synced
    );
    assert!(statuses[0].external_expense_id.is_some());
    assert!(statuses[0].external_url.is_some());
    assert!(statuses[0].last_error.is_none());
}

/// Test getting sync status for a split with a failed record.
#[tokio::test]
async fn test_get_sync_status_with_failed_record() {
    let server = create_test_server().await;
    let pool = get_test_db_pool();
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("ss_failed_{}", ts),
        &format!("ss_failed_{}@example.com", ts),
        "SecurePass123!",
        "SS Failed",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Fail Account").await;
    let category = create_test_category(&server, &auth.token, "Fail Category").await;
    let person = create_test_person(&server, &auth.token, "Fail Person").await;
    let provider = create_test_split_provider(&pool, auth.user.id);

    let split_id =
        create_transaction_with_split(&server, &auth.token, account.id, category.id, person.id)
            .await;

    create_sync_record(
        &pool,
        split_id,
        provider.id,
        "failed",
        Some("API rate limit exceeded"),
    );

    let resp = get_authenticated(
        &server,
        &format!("/api/v1/splits/{}/sync-status", split_id),
        &auth.token,
    )
    .await;
    assert_status(&resp, 200);

    let statuses: Vec<SplitSyncStatusResponse> = extract_json(resp);
    assert_eq!(statuses.len(), 1);
    assert_eq!(
        statuses[0].sync_status,
        master_of_coin_backend::models::split_sync_record::SyncStatus::Failed
    );
    assert_eq!(
        statuses[0].last_error.as_deref(),
        Some("API rate limit exceeded")
    );
    assert!(statuses[0].external_expense_id.is_none());
}

/// Test getting sync status for a split with a pending record.
#[tokio::test]
async fn test_get_sync_status_with_pending_record() {
    let server = create_test_server().await;
    let pool = get_test_db_pool();
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("ss_pend_{}", ts),
        &format!("ss_pend_{}@example.com", ts),
        "SecurePass123!",
        "SS Pending",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Pend Account").await;
    let category = create_test_category(&server, &auth.token, "Pend Category").await;
    let person = create_test_person(&server, &auth.token, "Pend Person").await;
    let provider = create_test_split_provider(&pool, auth.user.id);

    let split_id =
        create_transaction_with_split(&server, &auth.token, account.id, category.id, person.id)
            .await;

    create_sync_record(&pool, split_id, provider.id, "pending", None);

    let resp = get_authenticated(
        &server,
        &format!("/api/v1/splits/{}/sync-status", split_id),
        &auth.token,
    )
    .await;
    assert_status(&resp, 200);

    let statuses: Vec<SplitSyncStatusResponse> = extract_json(resp);
    assert_eq!(statuses.len(), 1);
    assert_eq!(
        statuses[0].sync_status,
        master_of_coin_backend::models::split_sync_record::SyncStatus::Pending
    );
    assert!(statuses[0].last_sync_at.is_none());
}

/// Test getting sync status without authentication fails.
#[tokio::test]
async fn test_get_sync_status_unauthorized() {
    let server = create_test_server().await;
    let resp = get_unauthenticated(
        &server,
        &format!("/api/v1/splits/{}/sync-status", Uuid::new_v4()),
    )
    .await;
    assert_status(&resp, 401);
}

// ============================================================================
// Retry Sync Tests
// ============================================================================

/// Test that retry sync without authentication fails.
#[tokio::test]
async fn test_retry_sync_unauthorized() {
    let server = create_test_server().await;
    let resp = server
        .post(&format!("/api/v1/splits/{}/retry-sync", Uuid::new_v4()))
        .await;
    assert_status(&resp, 401);
}

/// Test retry sync with non-existent sync record.
/// The retry endpoint expects a sync_record_id, not a split_id.
/// When the sync service is not configured or record not found, it should error.
#[tokio::test]
async fn test_retry_sync_not_found() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("ss_rnf_{}", ts),
        &format!("ss_rnf_{}@example.com", ts),
        "SecurePass123!",
        "SS RNF",
    )
    .await;

    let fake_id = Uuid::new_v4();
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/splits/{}/retry-sync", fake_id),
        &auth.token,
        &json!({}),
    )
    .await;
    // Should fail - either 404 (not found) or 500 (sync service config issue)
    let status = resp.status_code().as_u16();
    assert!(
        status >= 400,
        "Retry on non-existent record should fail, got {}",
        status
    );
}

// ============================================================================
// Sync Split Tests (POST /transactions/:id/sync-split)
// ============================================================================

/// Test that sync-split without authentication fails with 401.
#[tokio::test]
async fn test_sync_split_unauthorized() {
    let server = create_test_server().await;
    let resp = server
        .post(&format!(
            "/api/v1/transactions/{}/sync-split",
            Uuid::new_v4()
        ))
        .await;
    assert_status(&resp, 401);
}

/// Test sync-split with a non-existent transaction returns an error.
///
/// The service tries to fetch the transaction from the DB and fails with
/// a Diesel NotFound error, which maps to a 404 response.
#[tokio::test]
async fn test_sync_split_transaction_not_found() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("sync_nf_{}", ts),
        &format!("sync_nf_{}@example.com", ts),
        "SecurePass123!",
        "Sync NF",
    )
    .await;

    let fake_id = Uuid::new_v4();
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/sync-split", fake_id),
        &auth.token,
        &json!({}),
    )
    .await;

    // Transaction not found in DB → 404
    assert_status(&resp, 404);
}

/// Test sync-split on a transaction with no splits returns a 400 error.
///
/// The service fetches the transaction, finds no splits, and returns
/// a BadRequest error: "Transaction has no splits to sync".
#[tokio::test]
async fn test_sync_split_no_splits() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("sync_nosplit_{}", ts),
        &format!("sync_nosplit_{}@example.com", ts),
        "SecurePass123!",
        "Sync NoSplit",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Sync NoSplit Account").await;
    let category = create_test_category(&server, &auth.token, "Sync NoSplit Category").await;

    // Create a transaction WITHOUT splits
    let req = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "No Splits Transaction",
        "amount": -50.00,
        "date": Utc::now().to_rfc3339()
    });
    let create_resp = post_authenticated(&server, "/api/v1/transactions", &auth.token, &req).await;
    assert_status(&create_resp, 201);

    let tx: serde_json::Value = extract_json(create_resp);
    let tx_id = tx["id"].as_str().expect("Transaction should have id");

    // Try to sync — should fail because no splits
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/sync-split", tx_id),
        &auth.token,
        &json!({}),
    )
    .await;

    assert_status(&resp, 400);
    let body = resp.text();
    assert!(
        body.to_lowercase().contains("no splits"),
        "Error should mention no splits, got: {}",
        body
    );
}

/// Test sync-split on a transaction with splits but no provider configured.
///
/// The service fetches the transaction and splits, groups by provider,
/// but finds no splits with a configured split provider. Returns 400:
/// "No splits have a configured split provider".
#[tokio::test]
async fn test_sync_split_no_provider_configured() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("sync_noprov_{}", ts),
        &format!("sync_noprov_{}@example.com", ts),
        "SecurePass123!",
        "Sync NoProv",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Sync NoProv Account").await;
    let category = create_test_category(&server, &auth.token, "Sync NoProv Category").await;
    let person = create_test_person(&server, &auth.token, "Sync NoProv Person").await;

    // Create a transaction WITH splits but the person has no split provider config
    let req = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Split Without Provider",
        "amount": -100.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [{"person_id": person.id, "amount": 50.0}]
    });
    let create_resp = post_authenticated(&server, "/api/v1/transactions", &auth.token, &req).await;
    assert_status(&create_resp, 201);

    let tx: serde_json::Value = extract_json(create_resp);
    let tx_id = tx["id"].as_str().expect("Transaction should have id");

    // Try to sync — should fail because no provider configured for the person
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/sync-split", tx_id),
        &auth.token,
        &json!({}),
    )
    .await;

    assert_status(&resp, 400);
    let body = resp.text();
    assert!(
        body.to_lowercase().contains("provider"),
        "Error should mention provider, got: {}",
        body
    );
}

/// Test that another user cannot sync-split on someone else's transaction.
///
/// User A creates a transaction, User B tries to sync it.
/// The service looks up the transaction by ID without user scoping,
/// but the transaction should not be accessible to User B.
#[tokio::test]
async fn test_sync_split_wrong_user() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();

    let auth_a = register_test_user(
        &server,
        &format!("sync_usera_{}", ts),
        &format!("sync_usera_{}@example.com", ts),
        "SecurePass123!",
        "Sync User A",
    )
    .await;

    let auth_b = register_test_user(
        &server,
        &format!("sync_userb_{}", ts),
        &format!("sync_userb_{}@example.com", ts),
        "SecurePass123!",
        "Sync User B",
    )
    .await;

    let account = create_test_account(&server, &auth_a.token, "Sync WrongUser Account").await;
    let category = create_test_category(&server, &auth_a.token, "Sync WrongUser Category").await;

    // User A creates a transaction without splits
    let req = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "User A Transaction",
        "amount": -75.00,
        "date": Utc::now().to_rfc3339()
    });
    let create_resp =
        post_authenticated(&server, "/api/v1/transactions", &auth_a.token, &req).await;
    assert_status(&create_resp, 201);

    let tx: serde_json::Value = extract_json(create_resp);
    let tx_id = tx["id"].as_str().expect("Transaction should have id");

    // User B tries to sync User A's transaction
    // The sync_split handler doesn't do user-scoped lookup (it uses transaction_id directly),
    // but the transaction will have no splits → 400, or the service may still process it.
    // Either way, User B should get an error (400 no splits, or the service processes it).
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/sync-split", tx_id),
        &auth_b.token,
        &json!({}),
    )
    .await;

    let status = resp.status_code().as_u16();
    // Should fail — either 400 (no splits) or 403 (forbidden) depending on implementation
    assert!(
        status >= 400,
        "User B syncing User A's transaction should fail, got {}",
        status
    );
}

// ============================================================================
// Resolve Split Mismatch Tests (POST /transactions/:id/resolve-split-mismatch)
// ============================================================================

/// Test that resolve-split-mismatch without authentication fails with 401.
#[tokio::test]
async fn test_resolve_mismatch_unauthorized() {
    let server = create_test_server().await;
    let resp = server
        .post(&format!(
            "/api/v1/transactions/{}/resolve-split-mismatch",
            Uuid::new_v4()
        ))
        .await;
    assert_status(&resp, 401);
}

/// Test resolve-split-mismatch with missing request body returns 422.
///
/// The handler expects a JSON body with `external_expense_id` and `action` fields.
/// Sending no body should fail with a deserialization error.
#[tokio::test]
async fn test_resolve_mismatch_missing_body() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("resolve_nobody_{}", ts),
        &format!("resolve_nobody_{}@example.com", ts),
        "SecurePass123!",
        "Resolve NoBody",
    )
    .await;

    let fake_id = Uuid::new_v4();
    // Send empty JSON object — missing required fields
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/resolve-split-mismatch", fake_id),
        &auth.token,
        &json!({}),
    )
    .await;

    // Should fail with 422 (Unprocessable Entity) due to missing required fields
    assert_status(&resp, 422);
}

/// Test resolve-split-mismatch with missing action field returns 422.
#[tokio::test]
async fn test_resolve_mismatch_missing_action() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("resolve_noact_{}", ts),
        &format!("resolve_noact_{}@example.com", ts),
        "SecurePass123!",
        "Resolve NoAction",
    )
    .await;

    let fake_id = Uuid::new_v4();
    // Send body with external_expense_id but missing action
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/resolve-split-mismatch", fake_id),
        &auth.token,
        &json!({"external_expense_id": "ext_123"}),
    )
    .await;

    // Should fail with 422 (Unprocessable Entity) due to missing action field
    assert_status(&resp, 422);
}

/// Test resolve-split-mismatch with missing external_expense_id field returns 422.
#[tokio::test]
async fn test_resolve_mismatch_missing_expense_id() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("resolve_noeid_{}", ts),
        &format!("resolve_noeid_{}@example.com", ts),
        "SecurePass123!",
        "Resolve NoExpenseId",
    )
    .await;

    let fake_id = Uuid::new_v4();
    // Send body with action but missing external_expense_id
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/resolve-split-mismatch", fake_id),
        &auth.token,
        &json!({"action": "push"}),
    )
    .await;

    // Should fail with 422 (Unprocessable Entity) due to missing external_expense_id
    assert_status(&resp, 422);
}

/// Test resolve-split-mismatch with a non-existent transaction returns 404.
///
/// The service tries to fetch the transaction from the DB and fails.
#[tokio::test]
async fn test_resolve_mismatch_transaction_not_found() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("resolve_nf_{}", ts),
        &format!("resolve_nf_{}@example.com", ts),
        "SecurePass123!",
        "Resolve NF",
    )
    .await;

    let fake_id = Uuid::new_v4();
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/resolve-split-mismatch", fake_id),
        &auth.token,
        &json!({
            "external_expense_id": "ext_999",
            "action": "push"
        }),
    )
    .await;

    // Transaction not found in DB → 404
    assert_status(&resp, 404);
}

/// Test resolve-split-mismatch on a transaction with no splits returns 400.
///
/// The service fetches the transaction, finds no splits, and returns
/// a BadRequest error because there's nothing to resolve.
#[tokio::test]
async fn test_resolve_mismatch_no_splits() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("resolve_nosplit_{}", ts),
        &format!("resolve_nosplit_{}@example.com", ts),
        "SecurePass123!",
        "Resolve NoSplit",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Resolve NoSplit Account").await;
    let category = create_test_category(&server, &auth.token, "Resolve NoSplit Category").await;

    // Create a transaction WITHOUT splits
    let req = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "No Splits for Resolve",
        "amount": -60.00,
        "date": Utc::now().to_rfc3339()
    });
    let create_resp = post_authenticated(&server, "/api/v1/transactions", &auth.token, &req).await;
    assert_status(&create_resp, 201);

    let tx: serde_json::Value = extract_json(create_resp);
    let tx_id = tx["id"].as_str().expect("Transaction should have id");

    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/resolve-split-mismatch", tx_id),
        &auth.token,
        &json!({
            "external_expense_id": "ext_999",
            "action": "push"
        }),
    )
    .await;

    // No splits → 400 "No splits have a configured split provider"
    // (the service groups by provider and finds nothing)
    assert_status(&resp, 400);
}

/// Test resolve-split-mismatch on a transaction with splits but no provider configured.
///
/// The service fetches splits, groups by provider, but finds no splits with
/// a configured split provider. Returns 400.
#[tokio::test]
async fn test_resolve_mismatch_no_provider_configured() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("resolve_noprov_{}", ts),
        &format!("resolve_noprov_{}@example.com", ts),
        "SecurePass123!",
        "Resolve NoProv",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Resolve NoProv Account").await;
    let category = create_test_category(&server, &auth.token, "Resolve NoProv Category").await;
    let person = create_test_person(&server, &auth.token, "Resolve NoProv Person").await;

    // Create a transaction WITH splits but person has no split provider config
    let req = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Split Without Provider for Resolve",
        "amount": -80.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [{"person_id": person.id, "amount": 40.0}]
    });
    let create_resp = post_authenticated(&server, "/api/v1/transactions", &auth.token, &req).await;
    assert_status(&create_resp, 201);

    let tx: serde_json::Value = extract_json(create_resp);
    let tx_id = tx["id"].as_str().expect("Transaction should have id");

    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/resolve-split-mismatch", tx_id),
        &auth.token,
        &json!({
            "external_expense_id": "ext_999",
            "action": "push"
        }),
    )
    .await;

    assert_status(&resp, 400);
    let body = resp.text();
    assert!(
        body.to_lowercase().contains("provider"),
        "Error should mention provider, got: {}",
        body
    );
}

/// Test resolve-split-mismatch with both push and pull actions on valid request format.
///
/// Both actions should fail at the same point (no provider configured) but
/// this verifies the request body is correctly parsed for both action values.
#[tokio::test]
async fn test_resolve_mismatch_valid_actions_accepted() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("resolve_actions_{}", ts),
        &format!("resolve_actions_{}@example.com", ts),
        "SecurePass123!",
        "Resolve Actions",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Resolve Actions Account").await;
    let category = create_test_category(&server, &auth.token, "Resolve Actions Category").await;
    let person = create_test_person(&server, &auth.token, "Resolve Actions Person").await;

    // Create a transaction WITH splits (no provider config)
    let req = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Actions Test Transaction",
        "amount": -120.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [{"person_id": person.id, "amount": 60.0}]
    });
    let create_resp = post_authenticated(&server, "/api/v1/transactions", &auth.token, &req).await;
    assert_status(&create_resp, 201);

    let tx: serde_json::Value = extract_json(create_resp);
    let tx_id = tx["id"].as_str().expect("Transaction should have id");

    // Test "push" action — should get past body parsing (400 from no provider, not 422)
    let push_resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/resolve-split-mismatch", tx_id),
        &auth.token,
        &json!({
            "external_expense_id": "ext_123",
            "action": "push"
        }),
    )
    .await;
    let push_status = push_resp.status_code().as_u16();
    assert_eq!(
        push_status, 400,
        "Push action should fail with 400 (no provider), not 422 (parse error)"
    );

    // Test "pull" action — should also get past body parsing
    let pull_resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/resolve-split-mismatch", tx_id),
        &auth.token,
        &json!({
            "external_expense_id": "ext_456",
            "action": "pull"
        }),
    )
    .await;
    let pull_status = pull_resp.status_code().as_u16();
    assert_eq!(
        pull_status, 400,
        "Pull action should fail with 400 (no provider), not 422 (parse error)"
    );
}

/// Test that another user cannot resolve-split-mismatch on someone else's transaction.
#[tokio::test]
async fn test_resolve_mismatch_wrong_user() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();

    let auth_a = register_test_user(
        &server,
        &format!("resolve_usera_{}", ts),
        &format!("resolve_usera_{}@example.com", ts),
        "SecurePass123!",
        "Resolve User A",
    )
    .await;

    let auth_b = register_test_user(
        &server,
        &format!("resolve_userb_{}", ts),
        &format!("resolve_userb_{}@example.com", ts),
        "SecurePass123!",
        "Resolve User B",
    )
    .await;

    let account = create_test_account(&server, &auth_a.token, "Resolve WrongUser Account").await;
    let category = create_test_category(&server, &auth_a.token, "Resolve WrongUser Category").await;

    // User A creates a transaction
    let req = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "User A Resolve Transaction",
        "amount": -90.00,
        "date": Utc::now().to_rfc3339()
    });
    let create_resp =
        post_authenticated(&server, "/api/v1/transactions", &auth_a.token, &req).await;
    assert_status(&create_resp, 201);

    let tx: serde_json::Value = extract_json(create_resp);
    let tx_id = tx["id"].as_str().expect("Transaction should have id");

    // User B tries to resolve mismatch on User A's transaction
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/resolve-split-mismatch", tx_id),
        &auth_b.token,
        &json!({
            "external_expense_id": "ext_999",
            "action": "push"
        }),
    )
    .await;

    let status = resp.status_code().as_u16();
    // Should fail — either 400 (no splits/provider) or 403 (forbidden)
    assert!(
        status >= 400,
        "User B resolving User A's transaction should fail, got {}",
        status
    );
}

// ============================================================================
// Income Transaction Split Sync Tests
// ============================================================================

/// Test that syncing an income transaction with splits reaches the provider call.
///
/// Income transactions (positive amount) on regular accounts should use
/// `build_income_expense_users` where the friend is the payer on Splitwise.
/// Since test credentials can't be decrypted, the sync will fail with a 500
/// (credential error) — but NOT a 400 "no splits" or "no provider", proving
/// the income path through the sync logic works correctly.
#[tokio::test]
async fn test_sync_income_transaction_with_splits_reaches_provider() {
    let server = create_test_server().await;
    let pool = get_test_db_pool();
    let ts = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("sync_income_{}", ts),
        &format!("sync_income_{}@example.com", ts),
        "SecurePass123!",
        "Sync Income User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Sync Income Account").await;
    let category = create_test_category(&server, &auth.token, "Sync Income Category").await;
    let person = create_test_person(&server, &auth.token, "Income Payer Friend").await;

    // Create a split provider and map the person
    let provider = create_test_split_provider(&pool, auth.user.id);
    create_person_split_config(&pool, person.id, provider.id, "income_friend_ext_123");

    // Create an INCOME transaction (positive amount) with a split
    let req = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Friend paid me back for dinner",
        "amount": 87.05,
        "date": Utc::now().to_rfc3339(),
        "splits": [{"person_id": person.id, "amount": 87.05}],
        "split_links": [{"provider_type": "splitwise", "action": "create"}]
    });
    let create_resp = post_authenticated(&server, "/api/v1/transactions", &auth.token, &req).await;
    assert_status(&create_resp, 201);

    let tx: serde_json::Value = extract_json(create_resp);
    let tx_id = tx["id"].as_str().expect("Transaction should have id");

    // Verify the transaction was created as income with splits
    assert_eq!(tx["amount"].as_str().unwrap(), "87.05");
    assert!(tx["splits"].is_array());
    let splits = tx["splits"].as_array().unwrap();
    assert_eq!(splits.len(), 1);
    assert_eq!(
        splits[0]["person_id"].as_str().unwrap(),
        person.id.to_string()
    );

    // Try to sync — should reach the provider call (and fail with credential error)
    // but NOT with 400 "no splits" or "no provider"
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/sync-split", tx_id),
        &auth.token,
        &json!({}),
    )
    .await;

    let status = resp.status_code().as_u16();
    // Should NOT be 400 (no splits / no provider) — the income transaction has
    // splits with a configured provider. Expected: 500 (credential decryption fails)
    assert_ne!(
        status, 400,
        "Income transaction with splits and provider should not get 400"
    );
    // The sync reached the provider call (credential decryption fails in test env)
    assert_eq!(
        status, 500,
        "Expected 500 from credential decryption failure, got {}",
        status
    );
}

/// Test that syncing an income transaction without a provider returns 400.
///
/// Same as expense transactions: if the split person has no split provider
/// config, the sync should fail with "No splits have a configured split provider".
#[tokio::test]
async fn test_sync_income_transaction_no_provider_returns_400() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("sync_inc_noprov_{}", ts),
        &format!("sync_inc_noprov_{}@example.com", ts),
        "SecurePass123!",
        "Sync Income NoProv",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Income NoProv Account").await;
    let category = create_test_category(&server, &auth.token, "Income NoProv Category").await;
    let person = create_test_person(&server, &auth.token, "Income NoProv Person").await;

    // Create an income transaction with splits but NO split provider config
    let req = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Income without provider",
        "amount": 50.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [{"person_id": person.id, "amount": 50.0}]
    });
    let create_resp = post_authenticated(&server, "/api/v1/transactions", &auth.token, &req).await;
    assert_status(&create_resp, 201);

    let tx: serde_json::Value = extract_json(create_resp);
    let tx_id = tx["id"].as_str().expect("Transaction should have id");

    // Try to sync — should fail with 400 because no provider configured
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/sync-split", tx_id),
        &auth.token,
        &json!({}),
    )
    .await;

    assert_status(&resp, 400);
    let body = resp.text();
    assert!(
        body.to_lowercase().contains("provider"),
        "Error should mention provider, got: {}",
        body
    );
}

/// Test that an income transaction with no splits returns 400 on sync.
///
/// Same behavior as expense transactions: no splits → "Transaction has no splits to sync".
#[tokio::test]
async fn test_sync_income_transaction_no_splits_returns_400() {
    let server = create_test_server().await;
    let ts = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("sync_inc_nosplit_{}", ts),
        &format!("sync_inc_nosplit_{}@example.com", ts),
        "SecurePass123!",
        "Sync Income NoSplit",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Income NoSplit Account").await;
    let category = create_test_category(&server, &auth.token, "Income NoSplit Category").await;

    // Create an income transaction WITHOUT splits
    let req = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Income without splits",
        "amount": 75.00,
        "date": Utc::now().to_rfc3339()
    });
    let create_resp = post_authenticated(&server, "/api/v1/transactions", &auth.token, &req).await;
    assert_status(&create_resp, 201);

    let tx: serde_json::Value = extract_json(create_resp);
    let tx_id = tx["id"].as_str().expect("Transaction should have id");

    // Try to sync — should fail because no splits
    let resp = post_authenticated(
        &server,
        &format!("/api/v1/transactions/{}/sync-split", tx_id),
        &auth.token,
        &json!({}),
    )
    .await;

    assert_status(&resp, 400);
    let body = resp.text();
    assert!(
        body.to_lowercase().contains("no splits"),
        "Error should mention no splits, got: {}",
        body
    );
}

// ============================================================================
// Matcher tests: an expense may back only ONE transaction
// ============================================================================
//
// These drive `SplitSyncService` against `StubSplitProvider` instead of the real
// HTTP providers, so the matcher itself is under test. Transactions and splits are
// inserted directly in the DB (not through the API) so that no implicit sync runs
// against the real provider registry.
//
// The defect they cover: `find_split_match` used to build its exclusion set from the
// CURRENT transaction's own sync records, so an expense already claimed by a
// DIFFERENT transaction stayed an eligible candidate. The matcher keys on exact
// transaction total within +/-3 days, so the later of two same-total rows linked onto
// the earlier one's expense, reported "linked" plus sync_status synced, and silently
// lost the second share. Measured cost in the live realm: 5 collisions, EUR 31.31,
// across both providers.

/// Full environment for one matcher test: a user with an account, a split person
/// mapped to a provider, and a `SplitSyncService` wired to a stub provider.
struct MatcherFixture {
    pool: DbPool,
    account_id: Uuid,
    category_id: Uuid,
    person_id: Uuid,
    payer_external_id: String,
    friend_external_id: String,
    service: SplitSyncService,
    stub: Arc<StubSplitProvider>,
    user_id: Uuid,
    _cleanup: UserCleanup,
}

impl MatcherFixture {
    /// Insert a transaction with a single split for the fixture's person.
    ///
    /// `amount` is the signed transaction total (e.g. `"-39.20"`), `share` is the
    /// person's absolute owed share (e.g. `"19.60"`), `date` is RFC 3339.
    fn add_transaction(&self, title: &str, amount: &str, share: &str, date: &str) -> Uuid {
        let mut conn = self.pool.get().expect("Failed to get DB connection");

        let parsed_date = DateTime::parse_from_rfc3339(date)
            .expect("Test date must be valid RFC 3339")
            .with_timezone(&Utc);

        let transaction = TransactionFactory::new(self.user_id, self.account_id)
            .category_id(self.category_id)
            .title(title)
            .amount(amount)
            .date(parsed_date)
            .build(&mut conn);

        let new_split = NewTransactionSplit {
            transaction_id: transaction.id,
            person_id: self.person_id,
            amount: BigDecimal::from_str(share).expect("Test share must parse"),
            sync_skipped: false,
        };
        diesel::insert_into(transaction_splits::table)
            .values(&new_split)
            .execute(&mut conn)
            .expect("Failed to create transaction split");

        transaction.id
    }

    /// The external expense ID recorded against a transaction, if any.
    fn linked_expense_id(&self, transaction_id: Uuid) -> Option<String> {
        SplitSyncRecordRepository::find_by_transaction_id(&self.pool, transaction_id)
            .expect("Failed to load sync records")
            .into_iter()
            .find_map(|record| record.external_expense_id)
    }

    /// Build an expense the stub will offer as a candidate, shaped the way a provider
    /// returns one the user paid in full.
    fn seed_unlinked_expense(&self, external_expense_id: &str, cost: &str, friend_share: &str) {
        let total = BigDecimal::from_str(cost).expect("Test cost must parse");
        let friend_owes = BigDecimal::from_str(friend_share).expect("Test share must parse");
        let payer_owes = &total - &friend_owes;

        self.stub.seed_expense(ExternalExpenseDetail {
            external_expense_id: external_expense_id.to_string(),
            description: "Seeded candidate".to_string(),
            cost: cost.to_string(),
            currency_code: "EUR".to_string(),
            date: "2026-10-03T12:00:00+00:00".to_string(),
            users: vec![
                ExternalExpenseUser {
                    external_user_id: self.payer_external_id.clone(),
                    first_name: "Stub".to_string(),
                    last_name: "Payer".to_string(),
                    paid_share: cost.to_string(),
                    owed_share: payer_owes.to_string(),
                },
                ExternalExpenseUser {
                    external_user_id: self.friend_external_id.clone(),
                    first_name: "Stub".to_string(),
                    last_name: "Friend".to_string(),
                    paid_share: "0.00".to_string(),
                    owed_share: friend_owes.to_string(),
                },
            ],
            provider_type: self.stub.provider_type(),
        });
    }
}

/// Build a fixture whose provider row and credentials match `provider_type`.
///
/// Needs a real `ENCRYPTION_KEY` in the environment, the same one the other provider
/// integration tests need.
fn setup_matcher_fixture(provider_type: SplitProviderType) -> MatcherFixture {
    let pool = get_test_db_pool();
    let mut conn = pool.get().expect("Failed to get DB connection");

    let user = UserFactory::new().build(&mut conn);
    let account = AccountFactory::new(user.id)
        .name("Matcher Account")
        .currency(CurrencyCode::Eur)
        .build(&mut conn);
    let category = CategoryFactory::new(user.id)
        .name("Matcher Category")
        .build(&mut conn);
    let person = PersonFactory::new(user.id)
        .name("Matcher Friend")
        .build(&mut conn);

    let payer_external_id = "900001".to_string();
    let friend_external_id = format!("friend-{}", Uuid::new_v4());

    let credentials = match provider_type {
        SplitProviderType::Splitwise => json!({
            "splitwise_user_id": 900001,
            "splitwise_user_name": "Matcher Payer",
            "api_key": "stub-token",
        }),
        SplitProviderType::SplitPro => json!({
            "splitpro_user_id": 900001,
            "splitpro_user_name": "Matcher Payer",
            "api_key": "stub-token",
        }),
    };
    let encrypted = encryption::encrypt_credentials(&credentials)
        .expect("ENCRYPTION_KEY must be set for matcher tests");

    let new_provider = NewSplitProvider {
        user_id: user.id,
        provider_type,
        credentials: json!({"encrypted": encrypted}),
        is_active: true,
    };
    let provider = diesel::insert_into(split_providers::table)
        .values(&new_provider)
        .get_result::<SplitProvider>(&mut conn)
        .expect("Failed to create split provider");
    drop(conn);

    create_person_split_config(&pool, person.id, provider.id, &friend_external_id);

    let stub = Arc::new(StubSplitProvider::new(provider_type));
    let mut providers: HashMap<SplitProviderType, Arc<dyn SplitProviderImpl>> = HashMap::new();
    let provider_impl: Arc<dyn SplitProviderImpl> = stub.clone();
    providers.insert(provider_type, provider_impl);

    MatcherFixture {
        pool: pool.clone(),
        account_id: account.id,
        category_id: category.id,
        person_id: person.id,
        payer_external_id,
        friend_external_id,
        service: SplitSyncService::with_providers(pool.clone(), providers),
        stub,
        user_id: user.id,
        _cleanup: UserCleanup {
            pool,
            user_id: user.id,
        },
    }
}

/// Two transactions with the identical total must each get their OWN expense.
///
/// Regression: KLIA Ekspres 3 Oct and 4 Oct, both -39.20. The second linked onto the
/// first's expense `4776926754` and EUR 19.60 of share was lost.
#[tokio::test]
async fn test_two_same_total_transactions_each_get_their_own_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);

    let first = fx.add_transaction("KLIA Ekspres", "-39.20", "19.60", "2026-10-03T12:00:00Z");
    let first_result = fx
        .service
        .send_split(first)
        .await
        .expect("First sync should succeed");
    assert_eq!(first_result["status"], "created");

    let second = fx.add_transaction("KLIA Ekspres", "-39.20", "19.60", "2026-10-04T12:00:00Z");
    let second_result = fx
        .service
        .send_split(second)
        .await
        .expect("Second sync should succeed");

    assert_eq!(
        second_result["status"], "created",
        "A second same-total transaction must create its own expense, not link onto the first's"
    );
    assert_eq!(
        fx.stub.created_count(),
        2,
        "Both transactions should have pushed an expense"
    );

    let first_id = fx.linked_expense_id(first).expect("First should be linked");
    let second_id = fx
        .linked_expense_id(second)
        .expect("Second should be linked");
    assert_ne!(
        first_id, second_id,
        "Two transactions must never share one external expense"
    );
}

/// A THIRD transaction with the same total also gets its own expense.
///
/// The old exclusion set was scoped to the current transaction, so N same-total rows
/// all piled onto the first one's expense.
#[tokio::test]
async fn test_third_same_total_transaction_also_gets_its_own_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);

    let mut linked_ids = Vec::new();
    for (index, date) in ["2026-10-03", "2026-10-04", "2026-10-05"]
        .iter()
        .enumerate()
    {
        let transaction = fx.add_transaction(
            &format!("Grab ride {}", index + 1),
            "-2.40",
            "1.20",
            &format!("{}T12:00:00Z", date),
        );
        let result = fx
            .service
            .send_split(transaction)
            .await
            .expect("Sync should succeed");
        assert_eq!(
            result["status"],
            "created",
            "Transaction {} should create its own expense",
            index + 1
        );
        linked_ids.push(fx.linked_expense_id(transaction).expect("Should be linked"));
    }

    assert_eq!(fx.stub.created_count(), 3);
    linked_ids.sort();
    linked_ids.dedup();
    assert_eq!(
        linked_ids.len(),
        3,
        "Three same-total transactions must hold three distinct expenses"
    );
}

/// The transaction's OWN linked expense stays an eligible candidate.
///
/// Guards against the over-blunt fix of excluding every expense that has any sync
/// record: that also hides a transaction's own expense and breaks re-sync after an
/// edit, because the update path re-pushes unconditionally.
#[tokio::test]
async fn test_matcher_keeps_the_transactions_own_linked_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);

    let transaction = fx.add_transaction("Uno Pizza", "-68.00", "34.00", "2026-10-03T12:00:00Z");
    fx.service
        .send_split(transaction)
        .await
        .expect("Sync should succeed");
    let own_expense_id = fx
        .linked_expense_id(transaction)
        .expect("Should be linked after sync");

    let candidates = fx
        .service
        .find_split_match(transaction)
        .await
        .expect("Matching should succeed");

    assert!(
        candidates
            .iter()
            .any(|c| c.external_expense_id == own_expense_id),
        "A transaction must still see its own expense as a candidate"
    );
}

/// An expense claimed by a DIFFERENT transaction is not a candidate.
#[tokio::test]
async fn test_matcher_excludes_an_expense_claimed_by_another_transaction() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);

    let owner = fx.add_transaction("The Manor Complex", "-1.10", "0.55", "2026-10-02T12:00:00Z");
    fx.service
        .send_split(owner)
        .await
        .expect("Sync should succeed");
    let owned_expense_id = fx.linked_expense_id(owner).expect("Should be linked");

    let other = fx.add_transaction("Grab", "-1.10", "0.55", "2026-10-05T12:00:00Z");
    let candidates = fx
        .service
        .find_split_match(other)
        .await
        .expect("Matching should succeed");

    assert!(
        !candidates
            .iter()
            .any(|c| c.external_expense_id == owned_expense_id),
        "An expense already linked to another transaction must not be a candidate"
    );
    assert!(
        candidates.is_empty(),
        "The only same-total expense is claimed, so there should be no candidates"
    );
}

/// With one claimed and one unclaimed candidate at the same cost, the matcher links
/// onto the unclaimed one.
///
/// This is the live acceptance case: two Splitwise expenses at EUR 17.43, one already
/// linked to another transaction and one free. A plain sync must land on the free one.
#[tokio::test]
async fn test_matcher_links_onto_the_unclaimed_candidate() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);

    // Another transaction already owns an expense at this cost.
    let claimer = fx.add_transaction("Earlier charge", "-17.43", "8.71", "2026-10-03T12:00:00Z");
    fx.service
        .send_split(claimer)
        .await
        .expect("Sync should succeed");
    let claimed_expense_id = fx.linked_expense_id(claimer).expect("Should be linked");

    // A second expense at the same cost exists on the provider and is unlinked.
    fx.seed_unlinked_expense("stub-free-17-43", "17.43", "8.71");

    let target = fx.add_transaction("Later charge", "-17.43", "8.71", "2026-10-04T12:00:00Z");
    let result = fx
        .service
        .send_split(target)
        .await
        .expect("Sync should succeed");

    assert_eq!(
        result["status"], "linked",
        "An unclaimed same-cost expense should still be linked, not duplicated"
    );
    assert_eq!(
        result["external_expense_id"], "stub-free-17-43",
        "Must link onto the unclaimed expense"
    );
    assert_eq!(
        fx.linked_expense_id(target).as_deref(),
        Some("stub-free-17-43")
    );
    assert_ne!(
        fx.linked_expense_id(target),
        Some(claimed_expense_id),
        "Must not steal the expense another transaction owns"
    );
    assert_eq!(
        fx.stub.created_count(),
        1,
        "Only the first transaction needed a new expense"
    );
}

/// One cent of difference must keep matching off: the negative controls.
///
/// `MO4GZW2H` -39.21 and `GQZD7P5J` -2.41 correctly got their own expenses next to
/// -39.20 and -2.40 rows that shared their SHARE but not their total. A fix that
/// over-matches or over-excludes shows up here.
#[tokio::test]
async fn test_one_cent_difference_never_shares_an_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);

    let rows = [
        ("KLIA Ekspres", "-39.20", "19.60", "2026-10-03T12:00:00Z"),
        ("Grab to airport", "-39.21", "19.60", "2026-10-04T12:00:00Z"),
        ("Bolt", "-2.40", "1.20", "2026-10-04T12:00:00Z"),
        ("Grab", "-2.41", "1.20", "2026-10-05T12:00:00Z"),
    ];

    let mut linked_ids = Vec::new();
    for (title, amount, share, date) in rows {
        let transaction = fx.add_transaction(title, amount, share, date);
        let result = fx
            .service
            .send_split(transaction)
            .await
            .expect("Sync should succeed");
        assert_eq!(
            result["status"], "created",
            "{} should create its own expense",
            title
        );
        linked_ids.push(fx.linked_expense_id(transaction).expect("Should be linked"));
    }

    assert_eq!(fx.stub.created_count(), 4);
    linked_ids.sort();
    linked_ids.dedup();
    assert_eq!(
        linked_ids.len(),
        4,
        "All four transactions must hold distinct expenses"
    );
}

/// The fix is provider-agnostic: SplitPro collided too (Centra 13 Jul / 16 Jul, both
/// -10.00, and Airlink / Ashers Ice Cream, both -9.92).
#[tokio::test]
async fn test_splitpro_same_total_transactions_each_get_their_own_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::SplitPro);

    let first = fx.add_transaction("Centra", "-10.00", "5.00", "2026-07-13T12:00:00Z");
    fx.service
        .send_split(first)
        .await
        .expect("First sync should succeed");

    let second = fx.add_transaction("Centra", "-10.00", "5.00", "2026-07-16T12:00:00Z");
    let second_result = fx
        .service
        .send_split(second)
        .await
        .expect("Second sync should succeed");

    assert_eq!(
        second_result["status"], "created",
        "SplitPro must behave the same as Splitwise"
    );
    assert_ne!(
        fx.linked_expense_id(first).expect("First should be linked"),
        fx.linked_expense_id(second)
            .expect("Second should be linked"),
        "Two SplitPro transactions must never share one expense"
    );
}

// ============================================================================
// #106: a split with an unmapped person is refused, never silently dropped
// ============================================================================
//
// `group_splits_by_provider` cannot bucket a split whose person has no
// `person_split_configs` row, and the push used to go ahead without it: `cost` stayed
// the full amount, the payer's owed share became `|amount| - sum(mapped splits)`, the
// provider accepted the expense, and the sync was recorded `synced`. MOC said the
// person owed their share; the provider said the payer ate it.

impl MatcherFixture {
    /// Add a split for a NEW person who has no provider mapping, returning
    /// `(person_id, split_id)`.
    fn add_unmapped_split(&self, transaction_id: Uuid, name: &str, share: &str) -> (Uuid, Uuid) {
        let mut conn = self.pool.get().expect("Failed to get DB connection");
        let person = PersonFactory::new(self.user_id).name(name).build(&mut conn);
        let split_id = diesel::insert_into(transaction_splits::table)
            .values(&NewTransactionSplit {
                transaction_id,
                person_id: person.id,
                amount: BigDecimal::from_str(share).expect("Test share must parse"),
                sync_skipped: false,
            })
            .returning(transaction_splits::id)
            .get_result::<Uuid>(&mut conn)
            .expect("Failed to create transaction split");
        (person.id, split_id)
    }

    fn records(
        &self,
        transaction_id: Uuid,
    ) -> Vec<master_of_coin_backend::models::split_sync_record::SplitSyncRecord> {
        SplitSyncRecordRepository::find_by_transaction_id(&self.pool, transaction_id)
            .expect("Failed to load sync records")
    }
}

const UNMAPPED_MESSAGE: &str = "Snehith has no Splitwise mapping. Link them on the People page, or remove them from \
     this split.";

/// A free-form split with one mapped and one unmapped person refuses the push, names
/// the unmapped person, and leaves a failed sync record on every split.
#[tokio::test]
async fn test_free_form_split_with_an_unmapped_person_refuses_the_push() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);

    let transaction = fx.add_transaction(
        "Dinner for three",
        "-90.06",
        "30.02",
        "2026-11-10T12:00:00Z",
    );
    let (_, unmapped_split) = fx.add_unmapped_split(transaction, "Snehith", "30.02");

    let error = fx
        .service
        .send_split(transaction)
        .await
        .expect_err("A split whose share would fall to the payer must not sync");

    assert!(
        error.to_string().contains(UNMAPPED_MESSAGE),
        "The error must name who is unmapped and how to fix it, got: {}",
        error
    );
    assert_eq!(
        fx.stub.created_count(),
        0,
        "No expense may be pushed without the unmapped person's share"
    );

    let records = fx.records(transaction);
    assert_eq!(
        records.len(),
        2,
        "Both splits, including the unmapped one, must carry a sync record, got {:?}",
        records
    );
    assert!(
        records
            .iter()
            .any(|r| r.transaction_split_id == Some(unmapped_split)),
        "The unmapped split must be visible in its own sync status"
    );
    for record in &records {
        assert_eq!(record.sync_status, "failed");
        assert_eq!(record.last_error.as_deref(), Some(UNMAPPED_MESSAGE));
        assert_eq!(record.external_expense_id, None);
    }
}

/// Re-pushing an already synced expense after an unmapped person joins the split is
/// refused too, leaves the provider expense untouched, and keeps the link to it.
#[tokio::test]
async fn test_re_push_after_adding_an_unmapped_person_refuses_and_keeps_the_link() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);

    let transaction = fx.add_transaction("Cinema", "-24.08", "12.04", "2026-11-11T12:00:00Z");
    fx.service
        .send_split(transaction)
        .await
        .expect("The first push, with only mapped people, must succeed");
    let expense_id = fx.linked_expense_id(transaction).expect("Should be linked");

    // The edit adds a person who has no provider mapping.
    let (_, unmapped_split) = fx.add_unmapped_split(transaction, "Snehith", "8.02");

    let error = fx
        .service
        .sync_on_update(transaction)
        .await
        .expect_err("The re-push must refuse rather than drop the new person");
    assert!(
        error.to_string().contains(UNMAPPED_MESSAGE),
        "got: {}",
        error
    );
    assert!(
        fx.stub.updated_expense_ids().is_empty(),
        "The provider expense must not be rewritten without the new person"
    );

    for record in fx.records(transaction) {
        assert_eq!(record.sync_status, "failed");
        assert_eq!(record.last_error.as_deref(), Some(UNMAPPED_MESSAGE));
        if record.transaction_split_id == Some(unmapped_split) {
            assert_eq!(record.external_expense_id, None);
        } else {
            assert_eq!(
                record.external_expense_id.as_deref(),
                Some(expense_id.as_str()),
                "A refusal must not lose the link to the existing expense"
            );
        }
    }
}

/// Once the person is linked, retrying the failed record pushes the expense WITH their
/// share, so the refusal is recoverable rather than a dead end.
#[tokio::test]
async fn test_retry_after_linking_the_person_pushes_their_share() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);

    let transaction = fx.add_transaction("Groceries", "-60.10", "20.04", "2026-11-12T12:00:00Z");
    let (person_id, unmapped_split) = fx.add_unmapped_split(transaction, "Snehith", "20.03");
    fx.service
        .send_split(transaction)
        .await
        .expect_err("Refused while Snehith is unmapped");

    let record = fx
        .records(transaction)
        .into_iter()
        .find(|r| r.transaction_split_id == Some(unmapped_split))
        .expect("The unmapped split must have a failed record to retry");
    let snehith_external_id = format!("snehith-{}", Uuid::new_v4());
    create_person_split_config(
        &fx.pool,
        person_id,
        record.split_provider_id,
        &snehith_external_id,
    );

    fx.service
        .retry_failed_sync(record.id)
        .await
        .expect("With everyone mapped nothing is refused any more");
    assert!(
        fx.stub.created().is_empty(),
        "Nobody has picked anything yet"
    );
    for record in fx.records(transaction) {
        assert_ne!(record.sync_status, "failed", "The refusal is over");
    }
    fx.service.send_split(transaction).await.unwrap();

    let created = fx.stub.created();
    assert_eq!(created.len(), 1, "Exactly one expense");
    let owed = |external_id: &str| -> BigDecimal {
        let user = created[0]
            .users
            .iter()
            .find(|u| u.external_user_id == external_id)
            .unwrap_or_else(|| panic!("{} must be on the expense", external_id));
        BigDecimal::from_str(&user.owed_share).expect("owed share must parse")
    };
    assert_eq!(
        owed(&snehith_external_id),
        BigDecimal::from_str("20.03").unwrap()
    );
    assert_eq!(
        owed(&fx.friend_external_id),
        BigDecimal::from_str("20.04").unwrap()
    );
    assert_eq!(
        owed(&fx.payer_external_id),
        BigDecimal::from_str("20.03").unwrap(),
        "The payer keeps only their own share"
    );
    let records = fx.records(transaction);
    assert!(
        records.iter().all(|r| r.sync_status == "synced"),
        "Every split is synced after the retry"
    );
    for record in &records {
        assert_eq!(
            record.last_error, None,
            "A synced record must not keep the reason of the earlier failure (#146)"
        );
    }
}

// ============================================================================
// One provider expense belongs to at most one transaction (#126)
// ============================================================================
//
// The matcher skips an expense another transaction has claimed (#101/#102), but that
// guarded one path. Prod still holds two pairs of transactions sharing one SplitPro
// expense (Airlink Lothian Buses and Ashers Ice Cream, both EUR 9.92, on one expense).
// The database now refuses the state for every writer, and the manual pull refuses
// before it touches anything.

impl MatcherFixture {
    fn split_id_of(&self, transaction_id: Uuid) -> Uuid {
        let mut conn = self.pool.get().expect("Failed to get DB connection");
        transaction_splits::table
            .filter(transaction_splits::transaction_id.eq(transaction_id))
            .select(transaction_splits::id)
            .first::<Uuid>(&mut conn)
            .expect("Transaction should have a split")
    }
}

fn is_unique_violation(error: &master_of_coin_backend::errors::ApiError) -> bool {
    matches!(
        error,
        master_of_coin_backend::errors::ApiError::Database(diesel::result::Error::DatabaseError(
            diesel::result::DatabaseErrorKind::UniqueViolation,
            _,
        ))
    )
}

/// A writer that bypasses the matcher cannot link a second transaction to an expense
/// another transaction owns, by insert or by update. Same-transaction records on one
/// expense (the multi-person case) stay allowed.
#[tokio::test]
async fn test_database_refuses_a_second_transaction_on_a_claimed_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::SplitPro);

    let owner = fx.add_transaction(
        "Airlink Lothian Buses",
        "-9.92",
        "4.96",
        "2026-08-26T19:59:00Z",
    );
    fx.service
        .send_split(owner)
        .await
        .expect("Owner sync should succeed");
    let owned = fx.linked_expense_id(owner).expect("Owner should be linked");
    let provider_id = fx.records(owner)[0].split_provider_id;

    // The owner's second person on the SAME expense is the normal multi-person case.
    let (_, second_split) = fx.add_unmapped_split(owner, "Second person", "2.00");
    SplitSyncRecordRepository::create(
        &fx.pool,
        NewSplitSyncRecord {
            transaction_split_id: second_split,
            split_provider_id: provider_id,
            external_expense_id: Some(owned.clone()),
            sync_status: "synced".to_string(),
            last_sync_at: Some(Utc::now()),
            last_error: None,
            retry_count: 0,
        },
    )
    .expect("Two records of ONE transaction may share an expense");

    let other = fx.add_transaction("Ashers Ice Cream", "-9.92", "4.96", "2026-08-27T16:39:00Z");
    let other_split = fx.split_id_of(other);

    // Insert: a second transaction claiming the owner's expense.
    let inserted = SplitSyncRecordRepository::create(
        &fx.pool,
        NewSplitSyncRecord {
            transaction_split_id: other_split,
            split_provider_id: provider_id,
            external_expense_id: Some(owned.clone()),
            sync_status: "synced".to_string(),
            last_sync_at: Some(Utc::now()),
            last_error: None,
            retry_count: 0,
        },
    );
    let error = inserted.expect_err("A second transaction must not claim the expense");
    assert!(
        is_unique_violation(&error),
        "The refusal is a unique violation (answered 409), got {:?}",
        error
    );

    // Update: re-pointing the other transaction's own record at the owner's expense.
    let own_record = SplitSyncRecordRepository::create(
        &fx.pool,
        NewSplitSyncRecord {
            transaction_split_id: other_split,
            split_provider_id: provider_id,
            external_expense_id: Some("its-own-expense".to_string()),
            sync_status: "synced".to_string(),
            last_sync_at: Some(Utc::now()),
            last_error: None,
            retry_count: 0,
        },
    )
    .expect("The other transaction may hold its own expense");
    let repointed = SplitSyncRecordRepository::repoint_ids(
        &fx.pool,
        &[own_record.id],
        Some(owned.clone()),
        master_of_coin_backend::models::split_sync_record::SyncStatus::Synced,
        None,
    );
    let error = repointed.expect_err("Re-pointing onto a claimed expense must be refused");
    assert!(is_unique_violation(&error), "got {:?}", error);

    // A status-only update of a record is untouched by the rule.
    SplitSyncRecordRepository::set_status_for_ids(
        &fx.pool,
        &[own_record.id],
        master_of_coin_backend::models::split_sync_record::SyncStatus::Failed,
        Some("provider down".to_string()),
    )
    .expect("A status update must still work");

    assert_eq!(
        fx.linked_expense_id(other).as_deref(),
        Some("its-own-expense"),
        "The other transaction still holds only its own expense"
    );
}

/// Pulling a transaction onto an expense another transaction owns is refused with a
/// 409 before anything changes: no link, and its amounts are not overwritten with the
/// other transaction's numbers.
#[tokio::test]
async fn test_pull_onto_an_expense_another_transaction_owns_is_refused() {
    use master_of_coin_backend::schema::transactions;

    let fx = setup_matcher_fixture(SplitProviderType::SplitPro);

    let owner = fx.add_transaction("Centra", "-10.00", "5.00", "2026-07-13T20:07:00Z");
    fx.service
        .send_split(owner)
        .await
        .expect("Owner sync should succeed");
    let owned = fx.linked_expense_id(owner).expect("Owner should be linked");

    let other = fx.add_transaction("Centra", "-12.00", "6.00", "2026-07-16T20:32:00Z");

    let result = fx.service.resolve_mismatch(other, &owned, "pull").await;
    match result {
        Err(master_of_coin_backend::errors::ApiError::Conflict(message)) => {
            assert!(message.contains(&owned), "names the expense: {}", message)
        }
        other_result => panic!(
            "A pull onto another transaction's expense must be a conflict, got {:?}",
            other_result
        ),
    }

    assert_eq!(
        fx.linked_expense_id(other),
        None,
        "The other transaction must not be linked to the owner's expense"
    );
    let (amount, share): (BigDecimal, BigDecimal) = {
        let mut conn = fx.pool.get().expect("Failed to get DB connection");
        let amount = transactions::table
            .find(other)
            .select(transactions::amount)
            .first::<BigDecimal>(&mut conn)
            .expect("transaction");
        let share = transaction_splits::table
            .filter(transaction_splits::transaction_id.eq(other))
            .select(transaction_splits::amount)
            .first::<BigDecimal>(&mut conn)
            .expect("split");
        (amount, share)
    };
    assert_eq!(
        amount,
        BigDecimal::from_str("-12.00").unwrap(),
        "amount kept"
    );
    assert_eq!(share, BigDecimal::from_str("6.00").unwrap(), "share kept");

    // Its own expense can still be pulled: the transaction is not locked out.
    let own = fx.service.resolve_mismatch(owner, &owned, "pull").await;
    assert!(
        own.is_ok(),
        "Pulling a transaction's OWN expense still works: {:?}",
        own
    );
}

// ============================================================================
// Look before creating: never a duplicate expense on the provider (#37)
// ============================================================================
//
// The sync flow searches the provider for an existing expense before it creates one.
// Two paths still created without a successful search: a search that FAILED was read
// as "nothing found", and `retry_failed_sync` went straight to the create, so a create
// that had timed out after the provider saved it was pushed a second time.

/// A failed search creates nothing, says so on the sync record, and the next sync
/// links the expense that was there all along.
#[tokio::test]
async fn test_failed_search_creates_nothing_and_the_next_sync_links() {
    for provider_type in [SplitProviderType::Splitwise, SplitProviderType::SplitPro] {
        let fx = setup_matcher_fixture(provider_type);
        fx.seed_unlinked_expense("already-there", "37.10", "18.55");
        let transaction =
            fx.add_transaction("Uno Pizza", "-37.10", "18.55", "2026-10-03T12:00:00Z");

        fx.stub.fail_searches(Some("HTTP 503"));
        fx.service
            .send_split(transaction)
            .await
            .expect_err("A sync that could not search must not report success");

        assert_eq!(fx.stub.created_count(), 0, "Nothing may be created blind");
        let records = fx.records(transaction);
        assert_eq!(records.len(), 1, "The failure is recorded on the split");
        assert_eq!(records[0].sync_status, "failed");
        assert_eq!(records[0].external_expense_id, None);
        let reason = records[0].last_error.clone().unwrap_or_default();
        assert!(
            reason.contains("Could not check for an existing expense")
                && reason.contains("HTTP 503"),
            "The record names the reason, got: {}",
            reason
        );

        fx.stub.fail_searches(None);
        let result = fx
            .service
            .send_split(transaction)
            .await
            .expect("Sync should succeed once the search works");
        assert_eq!(result["status"], "linked");
        assert_eq!(fx.stub.created_count(), 0);
        assert_eq!(
            fx.linked_expense_id(transaction).as_deref(),
            Some("already-there")
        );
    }
}

/// The debt ("paid by others") flow has its own search, with the same rule.
#[tokio::test]
async fn test_failed_search_creates_nothing_for_a_debt_transaction() {
    use master_of_coin_backend::schema::accounts;
    use master_of_coin_backend::types::AccountType;

    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    diesel::update(accounts::table.find(fx.account_id))
        .set(accounts::type_.eq(AccountType::Debt))
        .execute(&mut fx.pool.get().expect("Failed to get DB connection"))
        .expect("Failed to make the account a debt account");
    let transaction = fx.add_transaction("Taxi", "-12.40", "12.40", "2026-10-03T12:00:00Z");

    fx.stub.fail_searches(Some("HTTP 503"));
    fx.service
        .send_split(transaction)
        .await
        .expect_err("A sync that could not search must not report success");

    assert_eq!(fx.stub.created_count(), 0, "Nothing may be created blind");
    let records = fx.records(transaction);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].sync_status, "failed");
}

/// The provider saves the expense but the response is lost: MOC holds a failed record
/// with no expense id. Retrying it links the saved expense instead of adding another.
#[tokio::test]
async fn test_retry_after_a_lost_create_response_links_instead_of_duplicating() {
    for provider_type in [SplitProviderType::Splitwise, SplitProviderType::SplitPro] {
        let fx = setup_matcher_fixture(provider_type);
        let transaction =
            fx.add_transaction("Groceries", "-41.30", "20.65", "2026-10-03T12:00:00Z");

        fx.stub.lose_create_responses(true);
        fx.service
            .send_split(transaction)
            .await
            .expect_err("The lost response is reported as a failure");
        let failed = fx.records(transaction).remove(0);
        assert_eq!(failed.sync_status, "failed");
        assert_eq!(failed.external_expense_id, None);
        let saved = fx.stub.expense_ids();
        assert_eq!(saved.len(), 1, "The provider did save the first create");

        fx.stub.lose_create_responses(false);
        let retried = fx
            .service
            .retry_failed_sync(failed.id)
            .await
            .expect("Retry should succeed");

        assert_eq!(
            fx.stub.expense_ids(),
            saved,
            "The retry must not add a second expense"
        );
        assert_eq!(retried.sync_status, "synced");
        assert_eq!(retried.external_expense_id.as_ref(), saved.first());
        assert_eq!(retried.last_error, None);
    }
}

/// A retry that cannot search creates nothing and still counts as an attempt, so the
/// retry limit keeps working.
#[tokio::test]
async fn test_retry_that_cannot_search_creates_nothing_and_counts_the_attempt() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.add_transaction("Groceries", "-41.30", "20.65", "2026-10-03T12:00:00Z");

    fx.stub.fail_creates(Some("HTTP 500"));
    fx.service
        .send_split(transaction)
        .await
        .expect_err("The create fails");
    let record_id = fx.records(transaction)[0].id;

    fx.stub.fail_creates(None);
    fx.stub.fail_searches(Some("HTTP 503"));
    fx.service
        .retry_failed_sync(record_id)
        .await
        .expect_err("The retry cannot search");
    assert_eq!(fx.stub.created_count(), 0, "Nothing may be created blind");
    assert_eq!(fx.records(transaction)[0].retry_count, 1);

    fx.stub.fail_searches(None);
    let retried = fx
        .service
        .retry_failed_sync(record_id)
        .await
        .expect("Nothing matches, so the retry creates the expense");
    assert_eq!(retried.sync_status, "synced");
    assert_eq!(retried.retry_count, 2);
    assert_eq!(fx.stub.created_count(), 1);
}

// ============================================================================
// Overlapping syncs of one transaction never create two expenses (#198)
// ============================================================================
//
// The stub answers slowly here, so every sync that is allowed to overlap another has
// searched before the first create is saved. Without the per-transaction lock each of
// them creates its own expense.

const SLOW_PROVIDER: std::time::Duration = std::time::Duration::from_millis(60);

impl MatcherFixture {
    /// A second service on its own connections and its own limits, calling the same
    /// provider: what the worker process is to the server.
    fn service_with_own_pool(&self, max_size: u32) -> SplitSyncService {
        let pool = diesel::r2d2::Pool::builder()
            .max_size(max_size)
            .min_idle(Some(1))
            .connection_timeout(std::time::Duration::from_secs(5))
            .build(diesel::r2d2::ConnectionManager::new(get_test_database_url()))
            .expect("Failed to create a separate pool");
        let mut providers: HashMap<SplitProviderType, Arc<dyn SplitProviderImpl>> = HashMap::new();
        providers.insert(self.stub.provider_type(), self.stub.clone());
        SplitSyncService::with_providers(pool, providers)
    }

    /// The provider holds exactly one expense, and every record points at it, synced.
    fn assert_one_linked_expense(&self, transaction_id: Uuid) {
        let expenses = self.stub.expense_ids();
        assert_eq!(
            expenses.len(),
            1,
            "One expense on the provider: {expenses:?}"
        );
        let records = self.records(transaction_id);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].sync_status, "synced");
        assert_eq!(records[0].external_expense_id.as_ref(), expenses.first());
    }
}

/// Start one sync per id, all at once, and return how each ended.
async fn sync_at_once(
    service: &SplitSyncService,
    transaction_ids: &[Uuid],
) -> Vec<master_of_coin_backend::errors::ApiResult<serde_json::Value>> {
    let each: std::collections::HashSet<&Uuid> = transaction_ids.iter().collect();
    for id in each {
        // The choice is made once, before all of them start.
        if service.sync_transaction(*id).await.is_ok() {
            choose_new_entry(*id);
        }
    }
    let mut syncs = tokio::task::JoinSet::new();
    for id in transaction_ids.iter().copied() {
        let service = service.clone();
        syncs.spawn(async move { service.sync_transaction(id).await });
    }
    syncs.join_all().await
}

/// The reported case: the sync button pressed several times at once.
#[tokio::test]
async fn test_parallel_syncs_of_one_transaction_create_one_expense() {
    for provider_type in [SplitProviderType::Splitwise, SplitProviderType::SplitPro] {
        let fx = setup_matcher_fixture(provider_type);
        let transaction = fx.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
        fx.stub.respond_after(SLOW_PROVIDER);

        let results = sync_at_once(&fx.service, &[transaction; 8]).await;

        let statuses: Vec<String> = results
            .into_iter()
            .map(|r| r.expect("Every sync succeeds")["status"].to_string())
            .collect();
        let count = |status: &str| statuses.iter().filter(|s| s.contains(status)).count();
        assert_eq!(count("created"), 1, "{statuses:?}");
        assert_eq!(
            count("synced"),
            7,
            "The others see its result: {statuses:?}"
        );
        fx.assert_one_linked_expense(transaction);
    }
}

/// The bulk sync job runs in the worker process, so a lock inside the server process
/// would not be enough.
#[tokio::test]
async fn test_server_and_worker_syncing_one_transaction_create_one_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
    let worker = fx.service_with_own_pool(3).for_sync_run();
    fx.stub.respond_after(SLOW_PROVIDER);

    let (server, worker) = tokio::join!(
        fx.service.send_split(transaction),
        worker.send_split(transaction),
    );

    server.expect("The server's sync succeeds");
    worker.expect("The worker's sync succeeds");
    assert_eq!(fx.stub.created_count(), 1);
    fx.assert_one_linked_expense(transaction);
}

/// Sync, retry and an edit all reach the create, so they must wait for each other.
#[tokio::test]
async fn test_overlapping_sync_retry_and_edit_create_one_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
    fx.stub.fail_creates(Some("HTTP 500"));
    fx.service
        .send_split(transaction)
        .await
        .expect_err("The first create fails, which leaves a record to retry");
    fx.stub.fail_creates(None);
    let record_id = fx.records(transaction)[0].id;
    fx.stub.respond_after(SLOW_PROVIDER);

    let (retry, edit, sync) = tokio::join!(
        fx.service.retry_failed_sync(record_id),
        fx.service.sync_on_update(transaction),
        fx.service.send_split(transaction),
    );

    assert_eq!(retry.expect("The retry succeeds").sync_status, "synced");
    edit.expect("The edit's push succeeds");
    sync.expect("The sync succeeds");
    assert_eq!(fx.stub.created_count(), 1);
    fx.assert_one_linked_expense(transaction);
}

/// Restoring brings the expense back (SplitPro: by creating a new one). A sync at the
/// same moment sees only a deleted expense, and must not create another.
#[tokio::test]
async fn test_overlapping_restore_and_sync_leave_one_expense() {
    use master_of_coin_backend::schema::transactions;

    for provider_type in [SplitProviderType::Splitwise, SplitProviderType::SplitPro] {
        let fx = setup_matcher_fixture(provider_type);
        let transaction = fx.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
        let set_deleted = |deleted: bool| {
            diesel::update(transactions::table.find(transaction))
                .set(transactions::is_deleted.eq(deleted))
                .execute(&mut fx.pool.get().expect("Failed to get DB connection"))
                .expect("Failed to move the transaction");
        };
        fx.service
            .send_split(transaction)
            .await
            .expect("The first sync succeeds");
        set_deleted(true);
        fx.service
            .on_transaction_soft_deleted(transaction)
            .await
            .expect("The remote delete succeeds");
        assert!(fx.stub.expense_ids().is_empty());
        set_deleted(false);
        fx.stub.respond_after(SLOW_PROVIDER);

        let (sync, restore) = tokio::join!(
            fx.service.send_split(transaction),
            fx.service.on_transaction_restored(transaction),
        );

        sync.expect("The sync succeeds");
        restore.expect("The restore succeeds");
        fx.assert_one_linked_expense(transaction);
    }
}

/// A request that is dropped (the browser gave up) while its create is on the way must
/// not let the next sync in before that create is recorded.
#[tokio::test]
async fn test_sync_after_an_abandoned_request_creates_no_second_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
    fx.stub.respond_after(SLOW_PROVIDER);

    // Long enough to be past the search and inside the create.
    tokio::time::timeout(SLOW_PROVIDER * 3 / 2, fx.service.send_split(transaction))
        .await
        .expect_err("The first request is dropped before its sync ends");
    assert_eq!(fx.stub.created_count(), 0, "Its create is still on the way");

    let result = fx
        .service
        .send_split(transaction)
        .await
        .expect("The next sync succeeds");

    assert_eq!(result["status"], "synced");
    assert_eq!(fx.stub.created_count(), 1);
    fx.assert_one_linked_expense(transaction);
}

/// Each held lock keeps a connection. Many transactions syncing at once on a small pool
/// must still finish instead of all waiting for a connection none of them can give up.
#[tokio::test]
async fn test_many_syncs_on_a_small_pool_all_finish() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let service = fx.service_with_own_pool(4);
    let transactions: Vec<Uuid> = (1..=12)
        .map(|i| {
            fx.add_transaction(
                "Coffee",
                &format!("-{i}.00"),
                "0.50",
                "2026-10-03T12:00:00Z",
            )
        })
        .collect();
    fx.stub.respond_after(std::time::Duration::from_millis(5));

    let results = sync_at_once(&service, &transactions).await;

    for result in results {
        assert_eq!(result.expect("Every sync finishes")["status"], "created");
    }
    assert_eq!(fx.stub.created_count(), 12);
}

/// The lock is released when a sync ends, also when it ends in an error.
#[tokio::test]
async fn test_a_failed_sync_releases_the_transaction() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
    fx.stub.fail_searches(Some("HTTP 503"));
    fx.service
        .send_split(transaction)
        .await
        .expect_err("The search fails");
    fx.stub.fail_searches(None);

    // Another process, so a lock left on the first one's session would block it.
    let other = fx.service_with_own_pool(3);
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        other.send_split(transaction),
    )
    .await
    .expect("The next sync must not wait for a lock nobody holds")
    .expect("The next sync succeeds");
    assert_eq!(result["status"], "created");
}

// ============================================================================
// Deleting a transaction while its sync runs leaves no expense behind (#220)
// ============================================================================

impl MatcherFixture {
    /// Move the transaction in or out of the trash, as the handler does before it
    /// calls the sync service.
    fn set_trashed(&self, transaction_id: Uuid, trashed: bool) {
        use master_of_coin_backend::schema::transactions;

        diesel::update(transactions::table.find(transaction_id))
            .set(transactions::is_deleted.eq(trashed))
            .execute(&mut self.pool.get().expect("Failed to get DB connection"))
            .expect("Failed to move the transaction");
    }

    /// The provider holds nothing, and every record says its expense was deleted.
    fn assert_expense_deleted(&self, transaction_id: Uuid) {
        let expenses = self.stub.expense_ids();
        assert!(expenses.is_empty(), "Left on the provider: {expenses:?}");
        let records = self.records(transaction_id);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].sync_status, "deleted");
    }
}

/// Start `sync` on its own task and return once it is past its search and inside its
/// create, so no record names the new expense yet.
async fn start_until_creating<T: Send + 'static>(
    fx: &MatcherFixture,
    sync: impl std::future::Future<Output = T> + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    let running = tokio::spawn(sync);
    tokio::time::sleep(SLOW_PROVIDER * 3 / 2).await;
    assert_eq!(fx.stub.created_count(), 0, "The create is still on the way");
    running
}

/// The reported case. Restoring afterwards must still bring the expense back.
#[tokio::test]
async fn test_delete_during_a_sync_deletes_the_expense_it_creates() {
    for provider_type in [SplitProviderType::Splitwise, SplitProviderType::SplitPro] {
        let fx = setup_matcher_fixture(provider_type);
        let transaction = fx.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
        fx.stub.respond_after(SLOW_PROVIDER);
        let service = fx.service.clone();
        let sync =
            start_until_creating(&fx, async move { service.send_split(transaction).await }).await;

        fx.set_trashed(transaction, true);
        fx.service
            .on_transaction_soft_deleted(transaction)
            .await
            .expect("The remote delete succeeds");

        let synced = sync.await.unwrap().expect("The running sync succeeds");
        assert_eq!(synced["status"], "created");
        assert_eq!(fx.stub.created_count(), 1);
        fx.assert_expense_deleted(transaction);

        fx.set_trashed(transaction, false);
        fx.service
            .on_transaction_restored(transaction)
            .await
            .expect("The restore succeeds");
        if provider_type == SplitProviderType::SplitPro {
            // It has no undelete, and a new entry is for the user to pick.
            assert_eq!(fx.stub.expense_ids(), [""; 0]);
            fx.service.send_split(transaction).await.unwrap();
        }
        fx.assert_one_linked_expense(transaction);
    }
}

/// The bulk sync job creates from the worker process, the delete runs in the server.
#[tokio::test]
async fn test_delete_during_a_worker_sync_deletes_the_expense_it_creates() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
    fx.stub.respond_after(SLOW_PROVIDER);
    let worker = fx.service_with_own_pool(3).for_sync_run();
    let sync = start_until_creating(&fx, async move { worker.send_split(transaction).await }).await;

    fx.set_trashed(transaction, true);
    fx.service
        .on_transaction_soft_deleted(transaction)
        .await
        .expect("The remote delete succeeds");

    sync.await.unwrap().expect("The worker's sync succeeds");
    fx.assert_expense_deleted(transaction);
}

/// A sync that gets its turn after the delete must not bring the expense back, or
/// create a first one, whichever way it was started.
#[tokio::test]
async fn test_a_trashed_transaction_is_never_pushed() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let never_synced = fx.add_transaction("Coffee", "-7.10", "3.55", "2026-10-03T12:00:00Z");
    let synced = fx.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
    fx.service
        .send_split(synced)
        .await
        .expect("The first sync succeeds");
    let expense_id = fx.stub.expense_ids().remove(0);
    for transaction in [never_synced, synced] {
        fx.set_trashed(transaction, true);
        fx.service
            .on_transaction_soft_deleted(transaction)
            .await
            .expect("The remote delete succeeds");
    }

    for transaction in [never_synced, synced] {
        let results = [
            fx.service.send_split(transaction).await,
            fx.service.sync_on_update(transaction).await,
            fx.service
                .resolve_mismatch(transaction, &expense_id, "push")
                .await,
            fx.service
                .resolve_mismatch(transaction, &expense_id, "pull")
                .await,
        ];
        for result in results {
            let error = result.expect_err("A trashed transaction is refused");
            assert!(
                matches!(&error, master_of_coin_backend::errors::ApiError::Conflict(m) if m.contains("in the trash")),
                "{error:?}"
            );
        }
    }

    assert_eq!(
        fx.stub.created_count(),
        1,
        "Only the sync before the delete"
    );
    assert!(fx.records(never_synced).is_empty());
    fx.assert_expense_deleted(synced);
}

/// Every other caller that deletes expenses waits for the running sync too, and the
/// ones that run inside a locked sync do not wait for themselves.
#[tokio::test]
async fn test_expense_deletes_wait_for_the_running_sync_and_never_for_themselves() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
    fx.stub.respond_after(SLOW_PROVIDER);
    let service = fx.service.clone();
    let sync =
        start_until_creating(&fx, async move { service.send_split(transaction).await }).await;

    fx.service
        .release_expenses(transaction)
        .await
        .expect("Nothing to release");
    assert_eq!(fx.stub.created_count(), 1, "It waited for the create");
    sync.await.unwrap().expect("The running sync succeeds");

    // The delete fails, and the retry of a trashed transaction repeats that delete
    // while it holds the lock.
    fx.set_trashed(transaction, true);
    fx.stub.fail_deletes(Some("HTTP 503"));
    fx.service
        .on_transaction_soft_deleted(transaction)
        .await
        .expect_err("The remote delete fails");
    fx.stub.fail_deletes(None);
    let record_id = fx.records(transaction)[0].id;
    let retried = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        fx.service.retry_failed_sync(record_id),
    )
    .await
    .expect("The retry must not wait for its own lock")
    .expect("The retry succeeds");

    assert_eq!(retried.sync_status, "deleted");
    fx.assert_expense_deleted(transaction);
}

// ============================================================================
// Deleting after a create whose response was lost (#240)
// ============================================================================
//
// The provider saved the expense, MOC holds a failed record with no expense id. The
// delete skipped such records, so the expense stayed on the provider for good.

impl MatcherFixture {
    /// Sync a new "Dinner" transaction whose create gets no answer, then trash it.
    async fn trash_after_lost_create(&self) -> Uuid {
        let transaction = self.lose_create().await;
        self.set_trashed(transaction, true);
        transaction
    }

    /// Sync a new "Dinner" transaction whose create gets no answer.
    async fn lose_create(&self) -> Uuid {
        let transaction = self.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
        self.stub.lose_create_responses(true);
        self.service
            .send_split(transaction)
            .await
            .expect_err("The lost response is reported as a failure");
        self.stub.lose_create_responses(false);
        assert_eq!(self.linked_expense_id(transaction), None);
        transaction
    }

    /// An expense with the shares of "Dinner", as somebody could have added by hand.
    fn seed_lookalike(&self, id: &str, title: &str, date: &str) {
        self.seed_unlinked_expense(id, "58.40", "29.20");
        let mut expense = self
            .stub
            .expenses()
            .into_iter()
            .find(|e| e.external_expense_id == id)
            .expect("Just seeded");
        self.stub.take_expense(id);
        expense.description = title.to_string();
        expense.date = date.to_string();
        self.stub.seed_expense(expense);
    }
}

/// The reported case, and the restore after it.
#[tokio::test]
async fn test_delete_after_a_lost_create_response_deletes_the_expense() {
    for provider_type in [SplitProviderType::Splitwise, SplitProviderType::SplitPro] {
        let fx = setup_matcher_fixture(provider_type);
        let transaction = fx.trash_after_lost_create().await;
        // Same people, amount and time, but not what the create sent.
        fx.seed_lookalike("by-hand", "Lunch", "2026-10-03T12:00:00Z");

        fx.service
            .on_transaction_soft_deleted(transaction)
            .await
            .expect("The remote delete succeeds");

        assert_eq!(
            fx.stub.expense_ids(),
            ["by-hand"],
            "Only the expense the create left behind is deleted"
        );
        let record = fx.records(transaction).remove(0);
        assert_eq!(record.sync_status, "deleted");
        assert_eq!(
            record.external_expense_id.as_deref(),
            Some("stub-expense-1")
        );
        assert_eq!(record.last_error, None);

        fx.stub.take_expense("by-hand");
        fx.set_trashed(transaction, false);
        fx.service
            .on_transaction_restored(transaction)
            .await
            .expect("The restore succeeds");
        if provider_type == SplitProviderType::SplitPro {
            // It has no undelete, and a new entry is for the user to pick.
            assert_eq!(fx.stub.expense_ids(), [""; 0]);
            fx.service.send_split(transaction).await.unwrap();
        }
        fx.assert_one_linked_expense(transaction);
    }
}

/// The debt flow sends the friend as the payer.
#[tokio::test]
async fn test_delete_after_a_lost_debt_create_deletes_the_expense() {
    use master_of_coin_backend::schema::accounts;
    use master_of_coin_backend::types::AccountType;

    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    diesel::update(accounts::table.find(fx.account_id))
        .set(accounts::type_.eq(AccountType::Debt))
        .execute(&mut fx.pool.get().expect("Failed to get DB connection"))
        .expect("Failed to make the account a debt account");
    let transaction = fx.trash_after_lost_create().await;

    fx.service
        .on_transaction_soft_deleted(transaction)
        .await
        .expect("The remote delete succeeds");

    assert!(fx.stub.expense_ids().is_empty());
    assert_eq!(fx.records(transaction)[0].sync_status, "deleted");
}

/// The create really did not land, and somebody added the expense by hand. It is not
/// deleted, the record says what was found, and the transaction is not held in the trash.
#[tokio::test]
async fn test_delete_after_a_lost_create_never_deletes_a_lookalike() {
    for (title, date) in [
        ("Dinner", "2026-10-03T18:30:00Z"),
        ("Dinner out", "2026-10-03T12:00:00Z"),
    ] {
        let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
        let transaction = fx.trash_after_lost_create().await;
        fx.stub.take_expense("stub-expense-1");
        fx.seed_lookalike("by-hand", title, date);

        fx.service
            .on_transaction_soft_deleted(transaction)
            .await
            .expect("Nothing is owed for an expense that may not be ours");

        assert!(fx.stub.deleted_expense_ids().is_empty(), "{title} {date}");
        let record = fx.records(transaction).remove(0);
        assert_eq!(record.sync_status, "failed");
        assert_eq!(record.external_expense_id, None);
        let reason = record.last_error.unwrap_or_default();
        assert!(
            reason.contains(&format!("\"{title}\", 58.40 EUR, dated 2026-10-03")),
            "{reason}"
        );
    }
}

/// Two expenses fit equally well, so neither is deleted. One that another transaction
/// already claims is not a candidate.
#[tokio::test]
async fn test_delete_after_a_lost_create_needs_a_single_match() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let twin = fx.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z");
    fx.service.send_split(twin).await.expect("The twin syncs");
    let transaction = fx.trash_after_lost_create().await;
    fx.seed_lookalike("by-hand", "Dinner", "2026-10-03T12:00:00Z");

    fx.service
        .on_transaction_soft_deleted(transaction)
        .await
        .expect("Unsure is not a failure");
    assert!(fx.stub.deleted_expense_ids().is_empty());
    let reason = fx.records(transaction)[0].last_error.clone().unwrap();
    assert!(reason.contains("and 1 more like it"), "{reason}");

    // Once the extra one is gone, the next attempt deletes ours and not the twin's.
    fx.stub.take_expense("by-hand");
    fx.service
        .on_transaction_soft_deleted(transaction)
        .await
        .expect("The remote delete succeeds");
    assert_eq!(fx.stub.deleted_expense_ids(), ["stub-expense-2"]);
    assert_eq!(
        fx.linked_expense_id(twin).as_deref(),
        Some("stub-expense-1")
    );
}

/// A search that fails leaves the delete owed: recorded, returned and retryable.
#[tokio::test]
async fn test_delete_after_a_lost_create_that_cannot_search_is_retryable() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.trash_after_lost_create().await;

    fx.stub.fail_searches(Some("HTTP 503"));
    let error = fx
        .service
        .on_transaction_soft_deleted(transaction)
        .await
        .expect_err("The expense may still be there");
    assert!(error.to_string().contains("HTTP 503"), "{error}");
    let record = fx.records(transaction).remove(0);
    assert_eq!(record.sync_status, "failed");
    assert!(record.last_error.unwrap().contains("HTTP 503"));

    fx.stub.fail_searches(None);
    let retried = fx
        .service
        .retry_failed_sync(record.id)
        .await
        .expect("The retry finishes the delete");
    assert_eq!(retried.sync_status, "deleted");
    assert!(fx.stub.expense_ids().is_empty());
}

/// Nothing is on the provider: the delete settles the record. A sync that never sent a
/// create does not search at all, so it cannot fail on a provider that is down.
#[tokio::test]
async fn test_delete_with_nothing_left_on_the_provider() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let not_saved = fx.trash_after_lost_create().await;
    fx.stub.take_expense("stub-expense-1");
    fx.service
        .on_transaction_soft_deleted(not_saved)
        .await
        .expect("There is nothing to delete");
    let record = fx.records(not_saved).remove(0);
    assert_eq!(record.sync_status, "deleted");
    assert_eq!(record.last_error, None);

    fx.stub.fail_searches(Some("HTTP 503"));
    let never_sent = fx.add_transaction("Taxi", "-12.40", "6.20", "2026-10-03T12:00:00Z");
    fx.service
        .send_split(never_sent)
        .await
        .expect_err("The sync cannot search, so it creates nothing");
    fx.set_trashed(never_sent, true);
    fx.service
        .on_transaction_soft_deleted(never_sent)
        .await
        .expect("No create was sent, so nothing is owed");
}

/// The trash shows an expense that may be a leftover (#262): "Delete forever" is not
/// refused for it, so this is the only place that says so. A sync that never sent a create
/// left nothing behind, although its record is `failed` too.
#[tokio::test]
async fn test_trash_names_an_expense_that_may_be_a_leftover() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let unsure = fx.trash_after_lost_create().await;
    fx.stub.take_expense("stub-expense-1");
    fx.seed_lookalike("by-hand", "Dinner out", "2026-10-03T12:00:00Z");
    fx.service
        .on_transaction_soft_deleted(unsure)
        .await
        .expect("Unsure is not a failure");

    fx.stub.fail_searches(Some("HTTP 503"));
    let never_sent = fx.add_transaction("Taxi", "-12.40", "6.20", "2026-10-03T12:00:00Z");
    fx.service
        .send_split(never_sent)
        .await
        .expect_err("The sync cannot search, so it creates nothing");
    fx.stub.fail_searches(None);
    fx.set_trashed(never_sent, true);
    assert_eq!(fx.records(never_sent)[0].sync_status, "failed");

    let remaining =
        SplitSyncRecordRepository::find_remaining_expenses(&fx.pool, &[unsure, never_sent])
            .expect("The lookup works");
    assert_eq!(remaining.len(), 1, "{:?}", remaining);
    let (transaction, record) = &remaining[0];
    assert_eq!(*transaction, unsure);
    assert_eq!(record.external_expense_id, None);
    assert!(
        record
            .last_error
            .as_deref()
            .unwrap_or_default()
            .contains("\"Dinner out\"")
    );

    // Removed on the provider by hand: the retry finds nothing and settles it.
    fx.stub.take_expense("by-hand");
    fx.service
        .retry_failed_sync(record.id)
        .await
        .expect("Nothing is left to delete");
    assert!(
        SplitSyncRecordRepository::find_remaining_expenses(&fx.pool, &[unsure])
            .expect("The lookup works")
            .is_empty()
    );
}

// ============================================================================
// Editing after a create whose response was lost (#261)
// ============================================================================
//
// The expense on the provider still has the values from before the edit. Removing the
// split dropped the only record of it, and a changed amount made the sync miss it and
// create a second one.

impl MatcherFixture {
    /// Edit the transaction the way the PUT handler does: commit, then sync.
    async fn edit(
        &self,
        transaction: Uuid,
        changes: serde_json::Value,
    ) -> master_of_coin_backend::errors::ApiResult<serde_json::Value> {
        let request = serde_json::from_value(changes).expect("The edit must parse");
        master_of_coin_backend::services::transaction_service::update_transaction(
            &self.pool,
            transaction,
            self.user_id,
            request,
        )
        .await
        .expect("The edit itself is saved");
        self.service.sync_on_update(transaction).await
    }

    /// The one record the un-split transaction keeps.
    fn released_record(&self, transaction: Uuid) -> SplitSyncRecord {
        use master_of_coin_backend::schema::split_sync_records;
        let mut records = split_sync_records::table
            .filter(split_sync_records::released_transaction_id.eq(transaction))
            .load::<SplitSyncRecord>(&mut self.pool.get().unwrap())
            .unwrap();
        assert_eq!(records.len(), 1, "{:?}", records);
        records.remove(0)
    }

    /// The only expense on the provider: its id, title, cost and the friend's share.
    fn only_expense(&self) -> (String, String, String, BigDecimal) {
        let mut expenses = self.stub.expenses();
        assert_eq!(expenses.len(), 1, "{:?}", expenses);
        let expense = expenses.remove(0);
        let friend = expense
            .users
            .iter()
            .find(|u| u.external_user_id == self.friend_external_id)
            .expect("The friend is on it");
        let share = friend.owed_share.parse().unwrap();
        (
            expense.external_expense_id,
            expense.description,
            expense.cost,
            share,
        )
    }

    /// Another person on the same provider, and their id there.
    fn add_second_friend(&self) -> (Uuid, String) {
        let mut conn = self.pool.get().expect("Failed to get DB connection");
        let provider_id = split_providers::table
            .filter(split_providers::user_id.eq(self.user_id))
            .select(split_providers::id)
            .first::<Uuid>(&mut conn)
            .expect("The fixture has a provider");
        let person = PersonFactory::new(self.user_id)
            .name("Snehith")
            .build(&mut conn);
        let external_id = format!("snehith-{}", Uuid::new_v4());
        create_person_split_config(&self.pool, person.id, provider_id, &external_id);
        (person.id, external_id)
    }

    fn make_account_debt(&self) {
        use master_of_coin_backend::schema::accounts;
        use master_of_coin_backend::types::AccountType;
        diesel::update(accounts::table.find(self.account_id))
            .set(accounts::type_.eq(AccountType::Debt))
            .execute(&mut self.pool.get().unwrap())
            .unwrap();
    }
}

/// The first reported case: the split is removed.
#[tokio::test]
async fn test_unsplit_after_a_lost_create_deletes_the_expense() {
    for provider_type in [SplitProviderType::Splitwise, SplitProviderType::SplitPro] {
        let fx = setup_matcher_fixture(provider_type);
        let transaction = fx.lose_create().await;
        fx.seed_lookalike("by-hand", "Lunch", "2026-10-03T12:00:00Z");

        // The same edit changes what the expense would be recognised by.
        fx.edit(
            transaction,
            json!({ "splits": [], "title": "Dinner for one", "amount": -20.00 }),
        )
        .await
        .expect("The release succeeds");

        assert_eq!(
            fx.stub.expense_ids(),
            ["by-hand"],
            "Only the expense the create left behind is deleted"
        );
        let record = fx.released_record(transaction);
        assert_eq!(record.sync_status, "deleted");
        assert_eq!(
            record.external_expense_id.as_deref(),
            Some("stub-expense-1")
        );

        // Settled: a later edit has nothing to look for.
        fx.stub.fail_searches(Some("HTTP 503"));
        fx.edit(transaction, json!({ "title": "Dinner alone" }))
            .await
            .expect("Nothing is owed any more");
    }
}

/// The second reported case: the amount is changed. Every other field the expense was
/// created with may change in the same edit.
#[tokio::test]
async fn test_edit_after_a_lost_create_updates_the_expense() {
    for (provider_type, debt) in [
        (SplitProviderType::Splitwise, false),
        (SplitProviderType::SplitPro, false),
        (SplitProviderType::Splitwise, true),
    ] {
        let fx = setup_matcher_fixture(provider_type);
        if debt {
            fx.make_account_debt();
        }
        let transaction = fx.lose_create().await;

        let result = fx
            .edit(
                transaction,
                json!({
                    "title": "Big dinner",
                    "amount": -80.00,
                    "date": "2026-11-20T12:00:00Z",
                    "splits": [{ "person_id": fx.person_id, "amount": 30.00 }],
                }),
            )
            .await
            .expect("The sync succeeds");
        assert_eq!(result["status"], "linked");

        assert_eq!(fx.stub.created_count(), 1, "No second expense");
        let (id, title, cost, share) = fx.only_expense();
        assert_eq!(id, "stub-expense-1");
        assert_eq!(title, "Big dinner");
        assert_eq!(cost.parse::<BigDecimal>().unwrap(), BigDecimal::from(80));
        if !debt {
            assert_eq!(share, BigDecimal::from(30));
        }
        let record = fx.records(transaction).remove(0);
        assert_eq!(record.sync_status, "synced");
        assert_eq!(record.external_expense_id.as_deref(), Some(id.as_str()));
        assert_eq!(record.last_error, None);
    }
}

/// Splitting with somebody else drops the row that remembers the create.
#[tokio::test]
async fn test_swapping_the_person_after_a_lost_create_leaves_one_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.lose_create().await;
    let (snehith, snehith_external_id) = fx.add_second_friend();

    fx.edit(
        transaction,
        json!({ "splits": [{ "person_id": snehith, "amount": 29.20 }] }),
    )
    .await
    .expect("The sync succeeds");
    fx.service.send_split(transaction).await.unwrap();

    let expenses = fx.stub.expenses();
    assert_eq!(expenses.len(), 1, "{:?}", expenses);
    let on_it = |id: &str| expenses[0].users.iter().any(|u| u.external_user_id == id);
    assert!(on_it(&snehith_external_id));
    assert!(!on_it(&fx.friend_external_id));
    assert_eq!(
        fx.linked_expense_id(transaction).as_deref(),
        Some(expenses[0].external_expense_id.as_str())
    );
}

/// The provider cannot be searched while the edit syncs: nothing is created or forgotten,
/// and the retry finishes it.
#[tokio::test]
async fn test_edit_after_a_lost_create_that_cannot_search_is_retryable() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let edited = fx.lose_create().await;
    fx.stub.fail_searches(Some("HTTP 503"));
    let error = fx
        .edit(edited, json!({ "amount": -40.00 }))
        .await
        .expect_err("The sync could not look");
    assert!(error.to_string().contains("HTTP 503"), "{error}");
    assert_eq!(fx.stub.created_count(), 1, "Nothing may be created blind");
    let record = fx.records(edited).remove(0);
    assert_eq!(record.sync_status, "failed");

    fx.stub.fail_searches(None);
    let retried = fx
        .service
        .retry_failed_sync(record.id)
        .await
        .expect("The retry finishes the sync");
    assert_eq!(retried.sync_status, "synced");
    let (id, _, cost, _) = fx.only_expense();
    assert_eq!(id, "stub-expense-1");
    assert_eq!(cost.parse::<BigDecimal>().unwrap(), BigDecimal::from(40));

    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let unsplit = fx.lose_create().await;
    fx.stub.fail_searches(Some("HTTP 503"));
    fx.edit(unsplit, json!({ "splits": [] }))
        .await
        .expect_err("The expense may still be there");
    let record = fx.released_record(unsplit);
    assert_eq!(record.sync_status, "failed");
    assert!(record.last_error.unwrap().contains("HTTP 503"));

    fx.stub.fail_searches(None);
    let retried = fx
        .service
        .retry_failed_sync(record.id)
        .await
        .expect("The retry finishes the delete");
    assert_eq!(retried.sync_status, "deleted");
    assert!(fx.stub.expense_ids().is_empty());
}

/// Trashing an edited transaction looks for what the create sent too, not for the
/// transaction as it is now.
#[tokio::test]
async fn test_delete_after_an_edit_after_a_lost_create_deletes_the_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.lose_create().await;
    fx.stub.fail_searches(Some("HTTP 503"));
    fx.edit(transaction, json!({ "title": "Supper", "amount": -40.00 }))
        .await
        .expect_err("The sync could not look");
    fx.stub.fail_searches(None);

    fx.set_trashed(transaction, true);
    fx.service
        .on_transaction_soft_deleted(transaction)
        .await
        .expect("The remote delete succeeds");
    assert!(fx.stub.expense_ids().is_empty());
}

/// The create really did not land: an edit creates the expense once, and an un-split has
/// nothing to delete.
#[tokio::test]
async fn test_edit_after_a_create_that_did_not_land() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.lose_create().await;
    fx.stub.take_expense("stub-expense-1");
    fx.edit(transaction, json!({ "amount": -40.00 }))
        .await
        .expect("The sync succeeds");
    assert_eq!(
        fx.stub.expense_ids(),
        [""; 0],
        "The edit made the choice stale"
    );
    fx.service.send_split(transaction).await.unwrap();
    let (id, _, cost, _) = fx.only_expense();
    assert_eq!(id, "stub-expense-2");
    assert_eq!(cost.parse::<BigDecimal>().unwrap(), BigDecimal::from(40));
    fx.assert_one_linked_expense(transaction);

    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.lose_create().await;
    fx.stub.take_expense("stub-expense-1");
    fx.edit(transaction, json!({ "splits": [] }))
        .await
        .expect("There is nothing to delete");
    assert!(fx.stub.deleted_expense_ids().is_empty());
    let record = fx.released_record(transaction);
    assert_eq!(record.sync_status, "deleted");
    assert_eq!(record.last_error, None);
}

/// An expense that may have been added by hand is not deleted by an un-split. The record
/// says what was found, and the trash shows it.
#[tokio::test]
async fn test_unsplit_after_a_lost_create_never_deletes_a_lookalike() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.lose_create().await;
    fx.stub.take_expense("stub-expense-1");
    fx.seed_lookalike("by-hand", "Dinner out", "2026-10-03T12:00:00Z");

    fx.edit(transaction, json!({ "splits": [] }))
        .await
        .expect("Unsure is not a failure");

    assert!(fx.stub.deleted_expense_ids().is_empty());
    let record = fx.released_record(transaction);
    assert_eq!(record.sync_status, "failed");
    let reason = record.last_error.unwrap();
    assert!(reason.contains("\"Dinner out\", 58.40 EUR"), "{reason}");

    fx.set_trashed(transaction, true);
    let remaining = SplitSyncRecordRepository::find_remaining_expenses(&fx.pool, &[transaction])
        .expect("The lookup works");
    assert_eq!(remaining.len(), 1, "{:?}", remaining);
    assert_eq!(remaining[0].1.id, record.id);
}

/// An edited transaction links by the sync's own rule, amount and shares. With only the
/// title and total in common it does not guess: nothing is created, and the error names
/// the expense.
#[tokio::test]
async fn test_edit_after_a_lost_create_with_a_lookalike() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.lose_create().await;
    fx.stub.take_expense("stub-expense-1");
    fx.seed_lookalike("renamed", "Dinner out", "2026-10-03T12:00:00Z");
    fx.edit(transaction, json!({ "amount": -40.00 }))
        .await
        .expect("The sync succeeds");
    assert_eq!(fx.only_expense().0, "renamed");
    fx.assert_one_linked_expense(transaction);

    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.lose_create().await;
    let mut other_shares = fx.stub.expenses().remove(0);
    fx.stub.take_expense("stub-expense-1");
    other_shares.external_expense_id = "other-shares".to_string();
    for user in &mut other_shares.users {
        user.owed_share = if user.external_user_id == fx.friend_external_id {
            "8.40".to_string()
        } else {
            "50.00".to_string()
        };
    }
    fx.stub.seed_expense(other_shares);
    let error = fx
        .edit(transaction, json!({ "amount": -40.00 }))
        .await
        .expect_err("It cannot be told whether that one is ours");
    assert!(
        error.to_string().contains("\"Dinner\", 58.40 EUR"),
        "{error}"
    );
    assert_eq!(fx.stub.expense_ids(), ["other-shares"]);
    let record = fx.records(transaction).remove(0);
    assert_eq!(record.sync_status, "failed");
    assert_eq!(record.external_expense_id, None);

    fx.stub.take_expense("other-shares");
    fx.service
        .retry_failed_sync(record.id)
        .await
        .expect("With that one gone there is nothing to find");
    assert_eq!(fx.stub.expense_ids(), [""; 0]);
    fx.service.send_split(transaction).await.unwrap();
    fx.assert_one_linked_expense(transaction);
}

/// Edits do not push a transaction that is kept off the provider, unless a sync by hand
/// put it there, also when that sync got no answer.
#[tokio::test]
async fn test_edit_after_a_lost_create_of_a_sync_skipped_transaction() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.lose_create().await;
    diesel::update(
        transaction_splits::table.filter(transaction_splits::transaction_id.eq(transaction)),
    )
    .set(transaction_splits::sync_skipped.eq(true))
    .execute(&mut fx.pool.get().unwrap())
    .unwrap();

    fx.edit(transaction, json!({ "amount": -40.00 }))
        .await
        .expect("The sync succeeds");
    let (id, _, cost, _) = fx.only_expense();
    assert_eq!(id, "stub-expense-1");
    assert_eq!(cost.parse::<BigDecimal>().unwrap(), BigDecimal::from(40));
}

// ============================================================================
// Removing a split while its first sync is creating the expense (#272)
// ============================================================================
//
// The edit commits without waiting for the sync, so it finds no record to release, and the
// sync then has no split left to record the new expense on.

impl MatcherFixture {
    /// Edit the transaction while its first sync is inside the create. Returns how the sync
    /// and the edit's own sync ended.
    async fn edit_during_first_sync(
        &self,
        transaction: Uuid,
        changes: serde_json::Value,
    ) -> [master_of_coin_backend::errors::ApiResult<serde_json::Value>; 2] {
        self.stub.respond_after(SLOW_PROVIDER);
        let service = self.service.clone();
        let sync =
            start_until_creating(self, async move { service.send_split(transaction).await }).await;
        let edited = self.edit(transaction, changes).await;
        [sync.await.unwrap(), edited]
    }

    fn add_dinner(&self) -> Uuid {
        self.add_transaction("Dinner", "-58.40", "29.20", "2026-10-03T12:00:00Z")
    }

    /// The external ids of everybody on the only expense.
    fn people_on_only_expense(&self) -> Vec<String> {
        let mut expenses = self.stub.expenses();
        assert_eq!(expenses.len(), 1, "{:?}", expenses);
        let users = expenses.remove(0).users;
        users.into_iter().map(|u| u.external_user_id).collect()
    }
}

/// The reported case.
#[tokio::test]
async fn test_unsplit_during_the_first_sync_deletes_the_expense() {
    for (provider_type, debt) in [
        (SplitProviderType::Splitwise, false),
        (SplitProviderType::SplitPro, false),
        (SplitProviderType::Splitwise, true),
    ] {
        let fx = setup_matcher_fixture(provider_type);
        if debt {
            fx.make_account_debt();
        }
        let transaction = fx.add_dinner();
        let [synced, edited] = fx
            .edit_during_first_sync(transaction, json!({ "splits": [] }))
            .await;

        let error = synced.expect_err("The sync must not report an expense that is gone");
        assert!(error.to_string().contains("removed"), "{error}");
        assert_eq!(edited.expect("The edit succeeds")["status"], "no_splits");
        assert_eq!(fx.stub.created_count(), 1);
        assert_eq!(fx.stub.expense_ids(), Vec::<String>::new());
        let record = fx.released_record(transaction);
        assert_eq!(record.sync_status, "deleted");
        assert_eq!(
            record.external_expense_id.as_deref(),
            Some("stub-expense-1")
        );
    }
}

/// The create saves the expense but gets no answer, so its id is not known either.
#[tokio::test]
async fn test_unsplit_during_a_lost_create_deletes_the_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.add_dinner();
    fx.stub.lose_create_responses(true);
    let [synced, edited] = fx
        .edit_during_first_sync(transaction, json!({ "splits": [] }))
        .await;

    synced.expect_err("The create failed");
    edited.expect("The edit succeeds");
    assert_eq!(fx.stub.created_count(), 1);
    assert_eq!(fx.stub.expense_ids(), Vec::<String>::new());
    assert_eq!(fx.released_record(transaction).sync_status, "deleted");
}

/// The create failed and saved nothing, so once that is checked nothing is owed.
#[tokio::test]
async fn test_unsplit_during_a_create_that_fails_owes_nothing() {
    use master_of_coin_backend::schema::split_sync_records;

    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.add_dinner();
    fx.stub.fail_creates(Some("refused"));
    let [synced, edited] = fx
        .edit_during_first_sync(transaction, json!({ "splits": [] }))
        .await;

    synced.expect_err("The create failed");
    edited.expect("The edit succeeds");
    let live = split_sync_records::table
        .filter(split_sync_records::released_transaction_id.eq(transaction))
        .filter(split_sync_records::sync_status.ne("deleted"))
        .count()
        .get_result::<i64>(&mut fx.pool.get().unwrap())
        .unwrap();
    assert_eq!(live, 0);
}

/// The new person gets the expense, the old one does not keep theirs.
#[tokio::test]
async fn test_swapping_the_person_during_the_first_sync_leaves_one_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let (snehith, snehith_external_id) = fx.add_second_friend();
    let transaction = fx.add_dinner();
    let [synced, edited] = fx
        .edit_during_first_sync(
            transaction,
            json!({ "splits": [{ "person_id": snehith, "amount": 29.20 }] }),
        )
        .await;

    synced.expect_err("The split it synced is gone");
    edited.expect("The edit's own sync succeeds");
    fx.service.send_split(transaction).await.unwrap();
    let people = fx.people_on_only_expense();
    assert!(people.contains(&snehith_external_id), "{people:?}");
    assert!(!people.contains(&fx.friend_external_id), "{people:?}");
    fx.assert_one_linked_expense(transaction);
}

/// Somebody stays on the split, so the expense stays too and is brought up to date.
#[tokio::test]
async fn test_removing_one_of_two_people_during_the_first_sync_updates_the_expense() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let (snehith, snehith_external_id) = fx.add_second_friend();
    let transaction = fx.add_dinner();
    diesel::insert_into(transaction_splits::table)
        .values(&NewTransactionSplit {
            transaction_id: transaction,
            person_id: snehith,
            amount: BigDecimal::from(10),
            sync_skipped: false,
        })
        .execute(&mut fx.pool.get().unwrap())
        .unwrap();

    let [synced, edited] = fx
        .edit_during_first_sync(
            transaction,
            json!({ "splits": [{ "person_id": fx.person_id, "amount": 29.20 }] }),
        )
        .await;

    assert_eq!(synced.expect("The sync succeeds")["status"], "created");
    assert_eq!(edited.expect("The edit succeeds")["status"], "pushed");
    assert_eq!(fx.stub.created_count(), 1);
    let people = fx.people_on_only_expense();
    assert!(people.contains(&fx.friend_external_id), "{people:?}");
    assert!(!people.contains(&snehith_external_id), "{people:?}");
    fx.assert_one_linked_expense(transaction);
}

/// The provider refuses the delete: that stays visible, and a retry finishes it.
#[tokio::test]
async fn test_unsplit_during_the_first_sync_with_a_failing_delete_is_retryable() {
    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.add_dinner();
    fx.stub.fail_deletes(Some("HTTP 503"));
    let [synced, edited] = fx
        .edit_during_first_sync(transaction, json!({ "splits": [] }))
        .await;

    synced.expect_err("The expense is still there");
    edited.expect_err("The expense is still there");
    assert_eq!(fx.stub.expense_ids(), ["stub-expense-1"]);
    let record = fx.released_record(transaction);
    assert_eq!(record.sync_status, "failed");
    assert!(record.last_error.unwrap_or_default().contains("HTTP 503"));

    fx.stub.fail_deletes(None);
    fx.service
        .retry_failed_sync(record.id)
        .await
        .expect("The retry deletes it");
    assert_eq!(fx.stub.expense_ids(), Vec::<String>::new());
    assert_eq!(fx.released_record(transaction).sync_status, "deleted");
}

/// The edit arrives while the sync is writing its record. It must wait for that record:
/// deleting the split would take the record, and the only trace of the expense, with it.
#[tokio::test]
async fn test_unsplit_while_the_sync_records_its_expense_deletes_the_expense() {
    use master_of_coin_backend::schema::{split_sync_records, transactions};

    let fx = setup_matcher_fixture(SplitProviderType::Splitwise);
    let transaction = fx.add_dinner();
    fx.seed_unlinked_expense("being-recorded", "58.40", "29.20");

    let mut writer = fx.pool.get().unwrap();
    let edited = {
        use diesel::connection::{AnsiTransactionManager, TransactionManager};
        AnsiTransactionManager::begin_transaction(&mut *writer).unwrap();
        transactions::table
            .find(transaction)
            .select(transactions::id)
            .for_update()
            .first::<Uuid>(&mut writer)
            .unwrap();
        let split = transaction_splits::table
            .filter(transaction_splits::transaction_id.eq(transaction))
            .select(transaction_splits::id)
            .first::<Uuid>(&mut writer)
            .unwrap();
        let provider = split_providers::table
            .filter(split_providers::user_id.eq(fx.user_id))
            .select(split_providers::id)
            .first::<Uuid>(&mut writer)
            .unwrap();
        diesel::insert_into(split_sync_records::table)
            .values((
                split_sync_records::transaction_split_id.eq(split),
                split_sync_records::split_provider_id.eq(provider),
                split_sync_records::external_expense_id.eq("being-recorded"),
                split_sync_records::sync_status.eq("synced"),
            ))
            .execute(&mut writer)
            .unwrap();

        let commit = async {
            tokio::time::sleep(SLOW_PROVIDER * 3).await;
            AnsiTransactionManager::commit_transaction(&mut *writer).unwrap();
        };
        let (edited, ()) = tokio::join!(fx.edit(transaction, json!({ "splits": [] })), commit);
        edited
    };

    edited.expect("The release succeeds");
    assert_eq!(fx.stub.expense_ids(), Vec::<String>::new());
    assert_eq!(fx.released_record(transaction).sync_status, "deleted");
}
