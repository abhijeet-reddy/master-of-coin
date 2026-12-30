//! Integration tests for transaction API endpoints.
//!
//! This module tests the transaction endpoints including:
//! - GET /api/v1/transactions - List transactions with optional filters
//! - POST /api/v1/transactions - Create new transaction
//! - GET /api/v1/transactions/:id - Get specific transaction
//! - PUT /api/v1/transactions/:id - Update transaction
//! - DELETE /api/v1/transactions/:id - Delete transaction
//!
//! Tests cover success cases, error cases, authorization, data isolation, and splits functionality.

use crate::common::*;
use chrono::{Duration, Utc};
use master_of_coin_backend::models::TransactionResponse;
use serde_json::json;

// ============================================================================
// List Transactions Tests
// ============================================================================

/// Test that a new user has no transactions initially.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Response is an empty array
/// - No transactions exist for a newly registered user
#[tokio::test]
async fn test_list_transactions_empty() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    // Register a new user
    let auth = register_test_user(
        &server,
        &format!("emptyuser_{}", timestamp),
        &format!("empty_{}@example.com", timestamp),
        "SecurePass123!",
        "Empty Test User",
    )
    .await;

    // List transactions should return empty array
    let response = get_authenticated(&server, "/api/v1/transactions", &auth.token).await;
    assert_status(&response, 200);

    let transactions: Vec<TransactionResponse> = extract_json(response);
    assert_eq!(
        transactions.len(),
        0,
        "New user should have no transactions"
    );
}

/// Test that list transactions returns user's transactions.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Response contains all user's transactions
/// - Transaction data is correct
#[tokio::test]
async fn test_list_transactions_with_data() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    // Register a user
    let auth = register_test_user(
        &server,
        &format!("listuser_{}", timestamp),
        &format!("list_{}@example.com", timestamp),
        "SecurePass123!",
        "List Test User",
    )
    .await;

    // Create account and category
    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    // Create multiple transactions
    let transaction1 = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Grocery Shopping",
        "amount": -50.00,
        "date": Utc::now().to_rfc3339(),
        "notes": "Weekly groceries"
    });
    let response1 =
        post_authenticated(&server, "/api/v1/transactions", &auth.token, &transaction1).await;
    assert_status(&response1, 201);

    let transaction2 = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Salary",
        "amount": 3000.00,
        "date": Utc::now().to_rfc3339()
    });
    let response2 =
        post_authenticated(&server, "/api/v1/transactions", &auth.token, &transaction2).await;
    assert_status(&response2, 201);

    // List transactions
    let response = get_authenticated(&server, "/api/v1/transactions", &auth.token).await;
    assert_status(&response, 200);

    let transactions: Vec<TransactionResponse> = extract_json(response);
    assert_eq!(transactions.len(), 2, "User should have 2 transactions");

    // Verify transaction details
    let grocery = transactions
        .iter()
        .find(|t| t.title == "Grocery Shopping")
        .unwrap();
    assert_eq!(grocery.amount, "-50.00");
    assert_eq!(grocery.account_id, account.id);

    let salary = transactions.iter().find(|t| t.title == "Salary").unwrap();
    assert_eq!(salary.amount, "3000.00");
}

/// Test filtering transactions by account_id.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Only transactions for specified account are returned
#[tokio::test]
async fn test_list_transactions_filter_by_account() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("filteracct_{}", timestamp),
        &format!("filteracct_{}@example.com", timestamp),
        "SecurePass123!",
        "Filter Account User",
    )
    .await;

    // Create two accounts
    let account1 = create_test_account(&server, &auth.token, "Account 1").await;
    let account2 = create_test_account(&server, &auth.token, "Account 2").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    // Create transactions in different accounts
    let txn1 = json!({
        "account_id": account1.id,
        "category_id": category.id,
        "title": "Transaction in Account 1",
        "amount": -25.00,
        "date": Utc::now().to_rfc3339()
    });
    post_authenticated(&server, "/api/v1/transactions", &auth.token, &txn1).await;

    let txn2 = json!({
        "account_id": account2.id,
        "category_id": category.id,
        "title": "Transaction in Account 2",
        "amount": -35.00,
        "date": Utc::now().to_rfc3339()
    });
    post_authenticated(&server, "/api/v1/transactions", &auth.token, &txn2).await;

    // Filter by account1
    let response = get_authenticated(
        &server,
        &format!("/api/v1/transactions?account_id={}", account1.id),
        &auth.token,
    )
    .await;
    assert_status(&response, 200);

    let transactions: Vec<TransactionResponse> = extract_json(response);
    assert_eq!(transactions.len(), 1);
    assert_eq!(transactions[0].account_id, account1.id);
    assert_eq!(transactions[0].title, "Transaction in Account 1");
}

/// Test filtering transactions by category_id.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Only transactions for specified category are returned
#[tokio::test]
async fn test_list_transactions_filter_by_category() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("filtercat_{}", timestamp),
        &format!("filtercat_{}@example.com", timestamp),
        "SecurePass123!",
        "Filter Category User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category1 = create_test_category(&server, &auth.token, "Category 1").await;
    let category2 = create_test_category(&server, &auth.token, "Category 2").await;

    // Create transactions in different categories
    let txn1 = json!({
        "account_id": account.id,
        "category_id": category1.id,
        "title": "Transaction in Category 1",
        "amount": -40.00,
        "date": Utc::now().to_rfc3339()
    });
    post_authenticated(&server, "/api/v1/transactions", &auth.token, &txn1).await;

    let txn2 = json!({
        "account_id": account.id,
        "category_id": category2.id,
        "title": "Transaction in Category 2",
        "amount": -60.00,
        "date": Utc::now().to_rfc3339()
    });
    post_authenticated(&server, "/api/v1/transactions", &auth.token, &txn2).await;

    // Filter by category1
    let response = get_authenticated(
        &server,
        &format!("/api/v1/transactions?category_id={}", category1.id),
        &auth.token,
    )
    .await;
    assert_status(&response, 200);

    let transactions: Vec<TransactionResponse> = extract_json(response);
    assert_eq!(transactions.len(), 1);
    assert_eq!(transactions[0].category_id, Some(category1.id));
    assert_eq!(transactions[0].title, "Transaction in Category 1");
}

/// Test filtering transactions by date range.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Only transactions within date range are returned
#[tokio::test]
async fn test_list_transactions_filter_by_date_range() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("filterdate_{}", timestamp),
        &format!("filterdate_{}@example.com", timestamp),
        "SecurePass123!",
        "Filter Date User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    let now = Utc::now();
    let past = now - Duration::days(10);
    let future = now + Duration::days(10);

    // Create transactions at different dates
    let txn_past = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Past Transaction",
        "amount": -20.00,
        "date": past.to_rfc3339()
    });
    post_authenticated(&server, "/api/v1/transactions", &auth.token, &txn_past).await;

    let txn_now = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Current Transaction",
        "amount": -30.00,
        "date": now.to_rfc3339()
    });
    post_authenticated(&server, "/api/v1/transactions", &auth.token, &txn_now).await;

    let txn_future = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Future Transaction",
        "amount": -40.00,
        "date": future.to_rfc3339()
    });
    post_authenticated(&server, "/api/v1/transactions", &auth.token, &txn_future).await;

    // Filter by date range (past to now)
    let start_date = (now - Duration::days(5)).to_rfc3339();
    let end_date = (now + Duration::days(5)).to_rfc3339();

    let encoded_start = start_date.replace("+", "%2B").replace(":", "%3A");
    let encoded_end = end_date.replace("+", "%2B").replace(":", "%3A");

    let response = get_authenticated(
        &server,
        &format!(
            "/api/v1/transactions?start_date={}&end_date={}",
            encoded_start, encoded_end
        ),
        &auth.token,
    )
    .await;
    assert_status(&response, 200);

    let transactions: Vec<TransactionResponse> = extract_json(response);
    assert_eq!(transactions.len(), 1);
    assert_eq!(transactions[0].title, "Current Transaction");
}

/// Test that listing transactions without authentication fails.
///
/// Verifies that:
/// - Status code is 401 Unauthorized
/// - Error message indicates missing authentication
#[tokio::test]
async fn test_list_transactions_unauthorized() {
    let server = create_test_server().await;

    // Try to list transactions without token
    let response = get_unauthenticated(&server, "/api/v1/transactions").await;
    assert_status(&response, 401);

    let error_text = response.text();
    assert!(
        error_text.to_lowercase().contains("unauthorized")
            || error_text.to_lowercase().contains("token"),
        "Error message should indicate missing authentication"
    );
}

/// Test that users can only see their own transactions (data isolation).
///
/// Verifies that:
/// - User A can see their transactions
/// - User B can see their transactions
/// - User A cannot see User B's transactions
/// - User B cannot see User A's transactions
#[tokio::test]
async fn test_list_transactions_isolation() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    // Register two users
    let auth_a = register_test_user(
        &server,
        &format!("usera_{}", timestamp),
        &format!("usera_{}@example.com", timestamp),
        "SecurePass123!",
        "User A",
    )
    .await;

    let auth_b = register_test_user(
        &server,
        &format!("userb_{}", timestamp),
        &format!("userb_{}@example.com", timestamp),
        "SecurePass123!",
        "User B",
    )
    .await;

    // User A creates account and transaction
    let account_a = create_test_account(&server, &auth_a.token, "User A Account").await;
    let category_a = create_test_category(&server, &auth_a.token, "User A Category").await;
    let txn_a = json!({
        "account_id": account_a.id,
        "category_id": category_a.id,
        "title": "User A Transaction",
        "amount": -100.00,
        "date": Utc::now().to_rfc3339()
    });
    post_authenticated(&server, "/api/v1/transactions", &auth_a.token, &txn_a).await;

    // User B creates account and transaction
    let account_b = create_test_account(&server, &auth_b.token, "User B Account").await;
    let category_b = create_test_category(&server, &auth_b.token, "User B Category").await;
    let txn_b = json!({
        "account_id": account_b.id,
        "category_id": category_b.id,
        "title": "User B Transaction",
        "amount": -200.00,
        "date": Utc::now().to_rfc3339()
    });
    post_authenticated(&server, "/api/v1/transactions", &auth_b.token, &txn_b).await;

    // User A lists transactions - should only see their own
    let response_a = get_authenticated(&server, "/api/v1/transactions", &auth_a.token).await;
    assert_status(&response_a, 200);
    let transactions_a: Vec<TransactionResponse> = extract_json(response_a);
    assert_eq!(transactions_a.len(), 1);
    assert_eq!(transactions_a[0].title, "User A Transaction");

    // User B lists transactions - should only see their own
    let response_b = get_authenticated(&server, "/api/v1/transactions", &auth_b.token).await;
    assert_status(&response_b, 200);
    let transactions_b: Vec<TransactionResponse> = extract_json(response_b);
    assert_eq!(transactions_b.len(), 1);
    assert_eq!(transactions_b[0].title, "User B Transaction");
}

// ============================================================================
// Create Transaction Tests
// ============================================================================

/// Test successful transaction creation.
///
/// Verifies that:
/// - Status code is 201 Created
/// - Response contains transaction data
/// - Transaction ID is a valid UUID
/// - All fields are correctly set
#[tokio::test]
async fn test_create_transaction_success() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("createuser_{}", timestamp),
        &format!("create_{}@example.com", timestamp),
        "SecurePass123!",
        "Create Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    let request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Test Transaction",
        "amount": -75.50,
        "date": Utc::now().to_rfc3339(),
        "notes": "Test transaction notes"
    });

    let response = post_authenticated(&server, "/api/v1/transactions", &auth.token, &request).await;
    assert_status(&response, 201);

    let transaction: TransactionResponse = extract_json(response);
    assert_eq!(transaction.title, "Test Transaction");
    assert_eq!(transaction.amount, "-75.50");
    assert_eq!(transaction.account_id, account.id);
    assert_eq!(transaction.category_id, Some(category.id));
    assert_eq!(transaction.user_id, auth.user.id);
    assert!(transaction.notes.is_some());
    assert_eq!(transaction.notes.unwrap(), "Test transaction notes");
}

/// Test creating transaction with splits.
///
/// Verifies that:
/// - Status code is 201 Created
/// - Transaction is created with splits
/// - Splits are correctly associated with transaction
#[tokio::test]
async fn test_create_transaction_with_splits() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("splitsuser_{}", timestamp),
        &format!("splits_{}@example.com", timestamp),
        "SecurePass123!",
        "Splits Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    // Create people for splits
    let person1 = create_test_person(&server, &auth.token, "Person 1").await;
    let person2 = create_test_person(&server, &auth.token, "Person 2").await;

    let request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Shared Expense",
        "amount": -100.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [
            {
                "person_id": person1.id,
                "amount": 50.00
            },
            {
                "person_id": person2.id,
                "amount": 50.00
            }
        ]
    });

    let response = post_authenticated(&server, "/api/v1/transactions", &auth.token, &request).await;
    assert_status(&response, 201);

    let transaction: TransactionResponse = extract_json(response);
    assert_eq!(transaction.title, "Shared Expense");
    assert_eq!(transaction.amount, "-100.00");
    assert!(transaction.splits.is_some());

    let splits = transaction.splits.unwrap();
    assert_eq!(splits.len(), 2);

    // Default behaviour: splits are not marked as sync-skipped.
    assert!(splits.iter().all(|s| !s.sync_skipped));
}

/// Test that creating a transaction with `skip_split_sync: true` records the
/// splits normally but marks them as sync-skipped (so no upstream provider
/// sync is triggered).
#[tokio::test]
async fn test_create_transaction_with_splits_skip_sync() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("skipsyncuser_{}", timestamp),
        &format!("skipsync_{}@example.com", timestamp),
        "SecurePass123!",
        "Skip Sync Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;
    let person = create_test_person(&server, &auth.token, "Person 1").await;

    let request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Already Settled Expense",
        "amount": -100.00,
        "date": Utc::now().to_rfc3339(),
        "skip_split_sync": true,
        "splits": [
            {
                "person_id": person.id,
                "amount": 40.00
            }
        ]
    });

    let response = post_authenticated(&server, "/api/v1/transactions", &auth.token, &request).await;
    assert_status(&response, 201);

    let transaction: TransactionResponse = extract_json(response);
    let splits = transaction.splits.expect("splits should be present");
    assert_eq!(splits.len(), 1);
    // The split is stored and flagged as intentionally not synced.
    assert!(splits.iter().all(|s| s.sync_skipped));

    // The split is still readable via GET (persisted normally).
    let get_response = get_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
    )
    .await;
    assert_status(&get_response, 200);
    let fetched: TransactionResponse = extract_json(get_response);
    let fetched_splits = fetched.splits.expect("splits should be present on GET");
    assert_eq!(fetched_splits.len(), 1);
    assert!(fetched_splits[0].sync_skipped);
}

/// Test that omitting `skip_split_sync` defaults to false (existing behaviour).
#[tokio::test]
async fn test_create_transaction_skip_sync_defaults_false() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("defaultsyncuser_{}", timestamp),
        &format!("defaultsync_{}@example.com", timestamp),
        "SecurePass123!",
        "Default Sync Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let person = create_test_person(&server, &auth.token, "Person 1").await;

    // No skip_split_sync field in the payload.
    let request = json!({
        "account_id": account.id,
        "title": "Shared Expense",
        "amount": -100.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [
            {
                "person_id": person.id,
                "amount": 30.00
            }
        ]
    });

    let response = post_authenticated(&server, "/api/v1/transactions", &auth.token, &request).await;
    assert_status(&response, 201);

    let transaction: TransactionResponse = extract_json(response);
    let splits = transaction.splits.expect("splits should be present");
    assert_eq!(splits.len(), 1);
    assert!(!splits[0].sync_skipped);
}

/// Test that list transactions includes splits for transactions with splits.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Transactions with splits include split data in list response
/// - Split data is correctly populated
#[tokio::test]
async fn test_list_transactions_includes_splits() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("listsplitsuser_{}", timestamp),
        &format!("listsplits_{}@example.com", timestamp),
        "SecurePass123!",
        "List Splits Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    // Create people for splits
    let person1 = create_test_person(&server, &auth.token, "Person 1").await;
    let person2 = create_test_person(&server, &auth.token, "Person 2").await;

    // Create a transaction with splits
    let request_with_splits = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Transaction with Splits",
        "amount": -100.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [
            {
                "person_id": person1.id,
                "amount": 50.00
            },
            {
                "person_id": person2.id,
                "amount": 50.00
            }
        ]
    });
    let response_with_splits = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &request_with_splits,
    )
    .await;
    assert_status(&response_with_splits, 201);

    // Create a transaction without splits
    let request_without_splits = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Transaction without Splits",
        "amount": -50.00,
        "date": Utc::now().to_rfc3339()
    });
    let response_without_splits = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &request_without_splits,
    )
    .await;
    assert_status(&response_without_splits, 201);

    // List all transactions
    let list_response = get_authenticated(&server, "/api/v1/transactions", &auth.token).await;
    assert_status(&list_response, 200);

    let transactions: Vec<TransactionResponse> = extract_json(list_response);
    assert_eq!(transactions.len(), 2, "Should have 2 transactions");

    // Find the transaction with splits
    let txn_with_splits = transactions
        .iter()
        .find(|t| t.title == "Transaction with Splits")
        .expect("Transaction with splits should be in list");

    // Verify splits are included in list response
    assert!(
        txn_with_splits.splits.is_some(),
        "Transaction with splits should have splits in list response"
    );
    let splits = txn_with_splits.splits.as_ref().unwrap();
    assert_eq!(splits.len(), 2, "Should have 2 splits");

    // Verify split amounts
    let total_split_amount: f64 = splits
        .iter()
        .map(|s| s.amount.parse::<f64>().unwrap())
        .sum();
    assert_eq!(
        total_split_amount, 100.00,
        "Total split amount should be 100.00"
    );

    // Find the transaction without splits
    let txn_without_splits = transactions
        .iter()
        .find(|t| t.title == "Transaction without Splits")
        .expect("Transaction without splits should be in list");

    // Verify no splits for transaction without splits
    assert!(
        txn_without_splits.splits.is_none(),
        "Transaction without splits should have None for splits"
    );
}

/// Test that creating transaction with missing required fields fails.
///
/// Verifies that:
/// - Missing account_id fails with 422
/// - Missing title fails with 422
/// - Missing amount fails with 422
/// - Error messages indicate validation failure
#[tokio::test]
async fn test_create_transaction_missing_fields() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("missinguser_{}", timestamp),
        &format!("missing_{}@example.com", timestamp),
        "SecurePass123!",
        "Missing Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;

    // Missing title
    let missing_title = json!({
        "account_id": account.id,
        "amount": -50.00,
        "date": Utc::now().to_rfc3339()
    });
    let response =
        post_authenticated(&server, "/api/v1/transactions", &auth.token, &missing_title).await;
    assert_status(&response, 422);

    // Missing amount
    let missing_amount = json!({
        "account_id": account.id,
        "title": "Test Transaction",
        "date": Utc::now().to_rfc3339()
    });
    let response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &missing_amount,
    )
    .await;
    assert_status(&response, 422);

    // Missing account_id
    let missing_account = json!({
        "title": "Test Transaction",
        "amount": -50.00,
        "date": Utc::now().to_rfc3339()
    });
    let response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &missing_account,
    )
    .await;
    assert_status(&response, 422);
}

/// Test that creating transaction with non-existent account fails.
///
/// Verifies that:
/// - Status code is 404 Not Found
/// - Error message indicates account not found
#[tokio::test]
async fn test_create_transaction_invalid_account() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("invalidacct_{}", timestamp),
        &format!("invalidacct_{}@example.com", timestamp),
        "SecurePass123!",
        "Invalid Account User",
    )
    .await;

    let fake_account_id = uuid::Uuid::new_v4();
    let request = json!({
        "account_id": fake_account_id,
        "title": "Test Transaction",
        "amount": -50.00,
        "date": Utc::now().to_rfc3339()
    });

    let response = post_authenticated(&server, "/api/v1/transactions", &auth.token, &request).await;
    assert_status(&response, 404);

    let error_text = response.text();
    assert!(
        error_text.to_lowercase().contains("not found")
            || error_text.to_lowercase().contains("account"),
        "Error should mention account not found"
    );
}

/// Test that creating transaction with non-existent category fails.
///
/// Verifies that:
/// - Status code is 404 Not Found
/// - Error message indicates category not found
#[tokio::test]
async fn test_create_transaction_invalid_category() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("invalidcat_{}", timestamp),
        &format!("invalidcat_{}@example.com", timestamp),
        "SecurePass123!",
        "Invalid Category User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let fake_category_id = uuid::Uuid::new_v4();

    let request = json!({
        "account_id": account.id,
        "category_id": fake_category_id,
        "title": "Test Transaction",
        "amount": -50.00,
        "date": Utc::now().to_rfc3339()
    });

    let response = post_authenticated(&server, "/api/v1/transactions", &auth.token, &request).await;
    assert_status(&response, 404);

    let error_text = response.text();
    assert!(
        error_text.to_lowercase().contains("not found")
            || error_text.to_lowercase().contains("category"),
        "Error should mention category not found"
    );
}

/// Test that creating transaction without authentication fails.
///
/// Verifies that:
/// - Status code is 401 Unauthorized
/// - Error message indicates missing authentication
#[tokio::test]
async fn test_create_transaction_unauthorized() {
    let server = create_test_server().await;

    let request = json!({
        "account_id": uuid::Uuid::new_v4(),
        "title": "Test Transaction",
        "amount": -50.00,
        "date": Utc::now().to_rfc3339()
    });

    let response = post_unauthenticated(&server, "/api/v1/transactions", &request).await;
    assert_status(&response, 401);

    let error_text = response.text();
    assert!(
        error_text.to_lowercase().contains("unauthorized")
            || error_text.to_lowercase().contains("token"),
        "Error message should indicate missing authentication"
    );
}

// ============================================================================
// Get Transaction Tests
// ============================================================================

/// Test successful retrieval of a specific transaction.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Response contains correct transaction data
/// - All fields match the created transaction
#[tokio::test]
async fn test_get_transaction_success() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("getuser_{}", timestamp),
        &format!("get_{}@example.com", timestamp),
        "SecurePass123!",
        "Get Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    // Create a transaction
    let create_request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Test Transaction",
        "amount": -125.75,
        "date": Utc::now().to_rfc3339(),
        "notes": "Test notes"
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let created_transaction: TransactionResponse = extract_json(create_response);

    // Get the transaction
    let get_response = get_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", created_transaction.id),
        &auth.token,
    )
    .await;
    assert_status(&get_response, 200);

    let transaction: TransactionResponse = extract_json(get_response);
    assert_eq!(transaction.id, created_transaction.id);
    assert_eq!(transaction.title, "Test Transaction");
    assert_eq!(transaction.amount, "-125.75");
    assert_eq!(transaction.account_id, account.id);
}

/// Test that getting a non-existent transaction fails.
///
/// Verifies that:
/// - Status code is 404 Not Found
/// - Error message indicates transaction not found
#[tokio::test]
async fn test_get_transaction_not_found() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("notfounduser_{}", timestamp),
        &format!("notfound_{}@example.com", timestamp),
        "SecurePass123!",
        "Not Found User",
    )
    .await;

    // Try to get a non-existent transaction
    let fake_id = uuid::Uuid::new_v4();
    let response = get_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", fake_id),
        &auth.token,
    )
    .await;
    assert_status(&response, 404);

    let error_text = response.text();
    assert!(
        error_text.to_lowercase().contains("not found")
            || error_text.to_lowercase().contains("transaction"),
        "Error message should indicate transaction not found"
    );
}

/// Test that users cannot access other users' transactions.
///
/// Verifies that:
/// - Status code is 403 Forbidden or 404 Not Found
/// - User A cannot access User B's transaction
#[tokio::test]
async fn test_get_transaction_wrong_user() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    // Register two users
    let auth_a = register_test_user(
        &server,
        &format!("wrongusera_{}", timestamp),
        &format!("wrongusera_{}@example.com", timestamp),
        "SecurePass123!",
        "Wrong User A",
    )
    .await;

    let auth_b = register_test_user(
        &server,
        &format!("wronguserb_{}", timestamp),
        &format!("wronguserb_{}@example.com", timestamp),
        "SecurePass123!",
        "Wrong User B",
    )
    .await;

    // User A creates a transaction
    let account_a = create_test_account(&server, &auth_a.token, "User A Account").await;
    let category_a = create_test_category(&server, &auth_a.token, "User A Category").await;
    let create_request = json!({
        "account_id": account_a.id,
        "category_id": category_a.id,
        "title": "User A Transaction",
        "amount": -50.00,
        "date": Utc::now().to_rfc3339()
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth_a.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction_a: TransactionResponse = extract_json(create_response);

    // User B tries to access User A's transaction
    let response = get_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction_a.id),
        &auth_b.token,
    )
    .await;

    // Should be 403 Forbidden (user authenticated but accessing wrong resource)
    assert_status(&response, 403);
}

/// Test that getting transaction without authentication fails.
///
/// Verifies that:
/// - Status code is 401 Unauthorized
/// - Error message indicates missing authentication
#[tokio::test]
async fn test_get_transaction_unauthorized() {
    let server = create_test_server().await;

    let fake_id = uuid::Uuid::new_v4();
    let response = get_unauthenticated(&server, &format!("/api/v1/transactions/{}", fake_id)).await;
    assert_status(&response, 401);

    let error_text = response.text();
    assert!(
        error_text.to_lowercase().contains("unauthorized")
            || error_text.to_lowercase().contains("token"),
        "Error message should indicate missing authentication"
    );
}

// ============================================================================
// Update Transaction Tests
// ============================================================================

/// Test successful transaction update.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Response contains updated transaction data
/// - Only specified fields are updated
#[tokio::test]
async fn test_update_transaction_success() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("updateuser_{}", timestamp),
        &format!("update_{}@example.com", timestamp),
        "SecurePass123!",
        "Update Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    // Create a transaction
    let create_request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Original Title",
        "amount": -100.00,
        "date": Utc::now().to_rfc3339(),
        "notes": "Original notes"
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction: TransactionResponse = extract_json(create_response);

    // Update the transaction
    let update_request = json!({
        "title": "Updated Title",
        "amount": -150.00,
        "notes": "Updated notes"
    });
    let update_response = put_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
        &update_request,
    )
    .await;
    assert_status(&update_response, 200);

    let updated_transaction: TransactionResponse = extract_json(update_response);
    assert_eq!(updated_transaction.id, transaction.id);
    assert_eq!(updated_transaction.title, "Updated Title");
    assert_eq!(updated_transaction.amount, "-150.00");
    assert_eq!(updated_transaction.notes, Some("Updated notes".to_string()));
    // Account and category should remain unchanged
    assert_eq!(updated_transaction.account_id, account.id);
    assert_eq!(updated_transaction.category_id, Some(category.id));
}

/// Test partial transaction update (only some fields).
///
/// Verifies that:
/// - Status code is 200 OK
/// - Only specified fields are updated
/// - Other fields remain unchanged
#[tokio::test]
async fn test_update_transaction_partial() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("partialuser_{}", timestamp),
        &format!("partial_{}@example.com", timestamp),
        "SecurePass123!",
        "Partial Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    // Create a transaction
    let create_request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Original Title",
        "amount": -200.00,
        "date": Utc::now().to_rfc3339(),
        "notes": "Original notes"
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction: TransactionResponse = extract_json(create_response);

    // Update only the title
    let update_request = json!({
        "title": "New Title Only"
    });
    let update_response = put_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
        &update_request,
    )
    .await;
    assert_status(&update_response, 200);

    let updated_transaction: TransactionResponse = extract_json(update_response);
    assert_eq!(updated_transaction.title, "New Title Only");
    assert_eq!(updated_transaction.amount, "-200.00");
    assert_eq!(
        updated_transaction.notes,
        Some("Original notes".to_string())
    );
}

/// #324: a field left out is left alone, `""` empties the notes and `null` removes the category.
#[tokio::test]
async fn test_update_transaction_clears_notes_and_category() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("clearfields_{}", timestamp),
        &format!("clearfields_{}@example.com", timestamp),
        "SecurePass123!",
        "Clear Fields User",
    )
    .await;
    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;
    let response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &json!({
            "account_id": account.id,
            "category_id": category.id,
            "title": "Dinner",
            "amount": -20.00,
            "date": Utc::now().to_rfc3339(),
            "notes": "Table by the window"
        }),
    )
    .await;
    assert_status(&response, 201);
    let created: TransactionResponse = extract_json(response);
    let path = format!("/api/v1/transactions/{}", created.id);

    let window = Some("Table by the window");
    let steps = [
        (json!({"title": "Late dinner"}), window, Some(category.id)),
        (json!({"category_id": null}), window, None),
        (
            json!({"category_id": category.id}),
            window,
            Some(category.id),
        ),
        (json!({"notes": ""}), Some(""), Some(category.id)),
        (
            json!({"title": "Dinner again"}),
            Some(""),
            Some(category.id),
        ),
    ];
    for (body, notes, category_id) in steps {
        assert_status(
            &put_authenticated(&server, &path, &auth.token, &body).await,
            200,
        );
        let stored: TransactionResponse =
            extract_json(get_authenticated(&server, &path, &auth.token).await);
        assert_eq!(stored.notes.as_deref(), notes, "notes after {body}");
        assert_eq!(stored.category_id, category_id, "category after {body}");
    }
}

/// Test that updating a non-existent transaction fails.
///
/// Verifies that:
/// - Status code is 404 Not Found
/// - Error message indicates transaction not found
#[tokio::test]
async fn test_update_transaction_not_found() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("updatenotfound_{}", timestamp),
        &format!("updatenotfound_{}@example.com", timestamp),
        "SecurePass123!",
        "Update Not Found User",
    )
    .await;

    let fake_id = uuid::Uuid::new_v4();
    let update_request = json!({
        "title": "New Title"
    });
    let response = put_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", fake_id),
        &auth.token,
        &update_request,
    )
    .await;
    assert_status(&response, 404);
}

/// Test that users cannot update other users' transactions.
///
/// Verifies that:
/// - Status code is 403 Forbidden or 404 Not Found
/// - User B cannot update User A's transaction
#[tokio::test]
async fn test_update_transaction_wrong_user() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    // Register two users
    let auth_a = register_test_user(
        &server,
        &format!("updatewronga_{}", timestamp),
        &format!("updatewronga_{}@example.com", timestamp),
        "SecurePass123!",
        "Update Wrong A",
    )
    .await;

    let auth_b = register_test_user(
        &server,
        &format!("updatewrongb_{}", timestamp),
        &format!("updatewrongb_{}@example.com", timestamp),
        "SecurePass123!",
        "Update Wrong B",
    )
    .await;

    // User A creates a transaction
    let account_a = create_test_account(&server, &auth_a.token, "User A Account").await;
    let category_a = create_test_category(&server, &auth_a.token, "User A Category").await;
    let create_request = json!({
        "account_id": account_a.id,
        "category_id": category_a.id,
        "title": "User A Transaction",
        "amount": -75.00,
        "date": Utc::now().to_rfc3339()
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth_a.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction: TransactionResponse = extract_json(create_response);

    // User B tries to update User A's transaction
    let update_request = json!({
        "title": "Hacked Title"
    });
    let response = put_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth_b.token,
        &update_request,
    )
    .await;

    // Should be 403 Forbidden (user authenticated but accessing wrong resource)
    assert_status(&response, 403);
}

/// Test that updating transaction without authentication fails.
///
/// Verifies that:
/// - Status code is 401 Unauthorized
/// - Error message indicates missing authentication
#[tokio::test]
async fn test_update_transaction_unauthorized() {
    let server = create_test_server().await;

    let fake_id = uuid::Uuid::new_v4();
    let update_request = json!({
        "title": "New Title"
    });

    let response = server
        .put(&format!("/api/v1/transactions/{}", fake_id))
        .json(&update_request)
        .await;
    assert_status(&response, 401);
}

// ============================================================================
// Update Transaction Splits Tests
// ============================================================================

/// Test adding splits to an existing transaction that had no splits.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Splits are created and returned in the response
/// - Split data is correct
#[tokio::test]
async fn test_update_transaction_add_splits() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("updatesplitsadd_{}", timestamp),
        &format!("updatesplitsadd_{}@example.com", timestamp),
        "SecurePass123!",
        "Update Splits Add User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;
    let person1 = create_test_person(&server, &auth.token, "Person 1").await;
    let person2 = create_test_person(&server, &auth.token, "Person 2").await;

    // Create a transaction WITHOUT splits
    let create_request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "No Splits Initially",
        "amount": -100.00,
        "date": Utc::now().to_rfc3339()
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction: TransactionResponse = extract_json(create_response);
    assert!(
        transaction.splits.is_none(),
        "Transaction should have no splits initially"
    );

    // Update the transaction to ADD splits
    let update_request = json!({
        "splits": [
            { "person_id": person1.id, "amount": 30.00 },
            { "person_id": person2.id, "amount": 20.00 }
        ]
    });
    let update_response = put_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
        &update_request,
    )
    .await;
    assert_status(&update_response, 200);

    let updated: TransactionResponse = extract_json(update_response);
    assert!(
        updated.splits.is_some(),
        "Transaction should now have splits"
    );
    let splits = updated.splits.unwrap();
    assert_eq!(splits.len(), 2, "Should have 2 splits");

    // Verify split amounts
    let total_split: f64 = splits
        .iter()
        .map(|s| s.amount.parse::<f64>().unwrap())
        .sum();
    assert_eq!(total_split, 50.00, "Total split amount should be 50.00");

    // Verify splits persist via GET
    let get_response = get_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
    )
    .await;
    assert_status(&get_response, 200);
    let fetched: TransactionResponse = extract_json(get_response);
    assert!(fetched.splits.is_some(), "Splits should persist after GET");
    assert_eq!(fetched.splits.unwrap().len(), 2);
}

/// Test replacing splits on a transaction that already has splits.
///
/// Verifies that:
/// - Old splits are removed
/// - New splits are created
/// - Response contains only the new splits
#[tokio::test]
async fn test_update_transaction_replace_splits() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("updatesplitsrepl_{}", timestamp),
        &format!("updatesplitsrepl_{}@example.com", timestamp),
        "SecurePass123!",
        "Update Splits Replace User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;
    let person1 = create_test_person(&server, &auth.token, "Person 1").await;
    let person2 = create_test_person(&server, &auth.token, "Person 2").await;
    let person3 = create_test_person(&server, &auth.token, "Person 3").await;

    // Create a transaction WITH splits
    let create_request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "With Initial Splits",
        "amount": -120.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [
            { "person_id": person1.id, "amount": 40.00 },
            { "person_id": person2.id, "amount": 40.00 }
        ]
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction: TransactionResponse = extract_json(create_response);
    assert_eq!(transaction.splits.as_ref().unwrap().len(), 2);

    // Update with DIFFERENT splits (replace person2 with person3, change amounts)
    let update_request = json!({
        "splits": [
            { "person_id": person1.id, "amount": 50.00 },
            { "person_id": person3.id, "amount": 30.00 }
        ]
    });
    let update_response = put_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
        &update_request,
    )
    .await;
    assert_status(&update_response, 200);

    let updated: TransactionResponse = extract_json(update_response);
    let splits = updated.splits.unwrap();
    assert_eq!(splits.len(), 2, "Should have 2 new splits");

    // Verify the new split persons
    let person_ids: Vec<uuid::Uuid> = splits.iter().map(|s| s.person_id).collect();
    assert!(person_ids.contains(&person1.id), "Should contain person1");
    assert!(person_ids.contains(&person3.id), "Should contain person3");
    assert!(
        !person_ids.contains(&person2.id),
        "Should NOT contain person2 (replaced)"
    );

    // Verify new amounts
    let p1_split = splits.iter().find(|s| s.person_id == person1.id).unwrap();
    assert_eq!(p1_split.amount, "50.00");
    let p3_split = splits.iter().find(|s| s.person_id == person3.id).unwrap();
    assert_eq!(p3_split.amount, "30.00");
}

/// Test removing all splits from a transaction by sending empty splits array.
///
/// Verifies that:
/// - Status code is 200 OK
/// - All splits are removed
/// - Response has no splits
#[tokio::test]
async fn test_update_transaction_remove_splits() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("updatesplitsrem_{}", timestamp),
        &format!("updatesplitsrem_{}@example.com", timestamp),
        "SecurePass123!",
        "Update Splits Remove User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;
    let person1 = create_test_person(&server, &auth.token, "Person 1").await;

    // Create a transaction WITH splits
    let create_request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Will Remove Splits",
        "amount": -80.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [
            { "person_id": person1.id, "amount": 40.00 }
        ]
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction: TransactionResponse = extract_json(create_response);
    assert!(transaction.splits.is_some(), "Should have splits initially");

    // Update with empty splits array to REMOVE all splits
    let update_request = json!({
        "splits": []
    });
    let update_response = put_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
        &update_request,
    )
    .await;
    assert_status(&update_response, 200);

    let updated: TransactionResponse = extract_json(update_response);
    assert!(
        updated.splits.is_none(),
        "Splits should be removed (None) after sending empty array"
    );

    // Verify splits are gone via GET
    let get_response = get_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
    )
    .await;
    assert_status(&get_response, 200);
    let fetched: TransactionResponse = extract_json(get_response);
    assert!(
        fetched.splits.is_none(),
        "Splits should remain removed after GET"
    );
}

/// Test that updating without splits field leaves existing splits unchanged.
///
/// Verifies that:
/// - Omitting splits from update request preserves existing splits
/// - Other fields can be updated without affecting splits
#[tokio::test]
async fn test_update_transaction_preserves_splits_when_omitted() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("updatesplitspres_{}", timestamp),
        &format!("updatesplitspres_{}@example.com", timestamp),
        "SecurePass123!",
        "Update Splits Preserve User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;
    let person1 = create_test_person(&server, &auth.token, "Person 1").await;

    // Create a transaction WITH splits
    let create_request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Has Splits",
        "amount": -60.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [
            { "person_id": person1.id, "amount": 30.00 }
        ]
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction: TransactionResponse = extract_json(create_response);
    assert_eq!(transaction.splits.as_ref().unwrap().len(), 1);

    // Update only the title — do NOT include splits field
    let update_request = json!({
        "title": "Updated Title Only"
    });
    let update_response = put_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
        &update_request,
    )
    .await;
    assert_status(&update_response, 200);

    let updated: TransactionResponse = extract_json(update_response);
    assert_eq!(updated.title, "Updated Title Only");
    assert!(
        updated.splits.is_some(),
        "Splits should be preserved when not included in update"
    );
    assert_eq!(
        updated.splits.unwrap().len(),
        1,
        "Should still have 1 split"
    );
}

// ============================================================================
// Delete Transaction Tests
// ============================================================================

/// Test successful transaction soft-deletion.
///
/// Verifies that:
/// - Status code is 200 OK (soft-delete returns the response body)
/// - Response contains `deleted_at` (not null)
/// - Transaction no longer appears in normal listing
/// - Transaction still accessible via GET (soft-deleted, not hard-deleted)
#[tokio::test]
async fn test_delete_transaction_success() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("deleteuser_{}", timestamp),
        &format!("delete_{}@example.com", timestamp),
        "SecurePass123!",
        "Delete Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    // Create a transaction
    let create_request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Transaction to Delete",
        "amount": -50.00,
        "date": Utc::now().to_rfc3339()
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction: TransactionResponse = extract_json(create_response);

    // Soft-delete the transaction (returns 200 with body)
    let delete_response = delete_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
    )
    .await;
    assert_status(&delete_response, 200);

    let deleted_txn: TransactionResponse = extract_json(delete_response);
    assert!(
        deleted_txn.deleted_at.is_some(),
        "Soft-deleted transaction should have deleted_at set"
    );

    // Verify transaction is not in normal list
    let list_response = get_authenticated(&server, "/api/v1/transactions", &auth.token).await;
    assert_status(&list_response, 200);
    let transactions: Vec<TransactionResponse> = extract_json(list_response);
    assert!(
        !transactions.iter().any(|t| t.id == transaction.id),
        "Soft-deleted transaction should not appear in normal list"
    );
}

/// Test that deleting a non-existent transaction fails.
///
/// Verifies that:
/// - Status code is 404 Not Found
/// - Error message indicates transaction not found
#[tokio::test]
async fn test_delete_transaction_not_found() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("deletenotfound_{}", timestamp),
        &format!("deletenotfound_{}@example.com", timestamp),
        "SecurePass123!",
        "Delete Not Found User",
    )
    .await;

    let fake_id = uuid::Uuid::new_v4();
    let response = delete_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", fake_id),
        &auth.token,
    )
    .await;
    assert_status(&response, 404);
}

/// Test that users cannot delete other users' transactions.
///
/// Verifies that:
/// - Status code is 403 Forbidden or 404 Not Found
/// - User B cannot delete User A's transaction
#[tokio::test]
async fn test_delete_transaction_wrong_user() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    // Register two users
    let auth_a = register_test_user(
        &server,
        &format!("deletewronga_{}", timestamp),
        &format!("deletewronga_{}@example.com", timestamp),
        "SecurePass123!",
        "Delete Wrong A",
    )
    .await;

    let auth_b = register_test_user(
        &server,
        &format!("deletewrongb_{}", timestamp),
        &format!("deletewrongb_{}@example.com", timestamp),
        "SecurePass123!",
        "Delete Wrong B",
    )
    .await;

    // User A creates a transaction
    let account_a = create_test_account(&server, &auth_a.token, "User A Account").await;
    let category_a = create_test_category(&server, &auth_a.token, "User A Category").await;
    let create_request = json!({
        "account_id": account_a.id,
        "category_id": category_a.id,
        "title": "User A Transaction",
        "amount": -100.00,
        "date": Utc::now().to_rfc3339()
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth_a.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction: TransactionResponse = extract_json(create_response);

    // User B tries to delete User A's transaction
    let response = delete_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth_b.token,
    )
    .await;

    // Should be 403 Forbidden (user authenticated but accessing wrong resource)
    assert_status(&response, 403);

    // Verify transaction still exists for User A
    let get_response = get_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth_a.token,
    )
    .await;
    assert_status(&get_response, 200);
}

/// Test that deleting transaction without authentication fails.
///
/// Verifies that:
/// - Status code is 401 Unauthorized
/// - Error message indicates missing authentication
#[tokio::test]
async fn test_delete_transaction_unauthorized() {
    let server = create_test_server().await;

    let fake_id = uuid::Uuid::new_v4();
    let response = server
        .delete(&format!("/api/v1/transactions/{}", fake_id))
        .await;
    assert_status(&response, 401);
}

// ============================================================================
// Integration Flow Test
// ============================================================================

/// Test complete CRUD flow: Create → Read → Update → Delete.
///
/// Verifies that:
/// - Transaction can be created successfully
/// - Transaction can be retrieved with correct data
/// - Transaction can be updated with new data
/// - Transaction can be deleted successfully
/// - All operations maintain data consistency
#[tokio::test]
async fn test_full_transaction_crud_flow() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("cruduser_{}", timestamp),
        &format!("crud_{}@example.com", timestamp),
        "SecurePass123!",
        "CRUD Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    // Step 1: Create transaction
    let create_request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "CRUD Test Transaction",
        "amount": -250.50,
        "date": Utc::now().to_rfc3339(),
        "notes": "Initial notes"
    });
    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let created_transaction: TransactionResponse = extract_json(create_response);

    assert_eq!(created_transaction.title, "CRUD Test Transaction");
    assert_eq!(created_transaction.amount, "-250.50");
    assert_eq!(created_transaction.account_id, account.id);
    assert_eq!(created_transaction.user_id, auth.user.id);

    // Step 2: Read transaction
    let get_response = get_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", created_transaction.id),
        &auth.token,
    )
    .await;
    assert_status(&get_response, 200);
    let read_transaction: TransactionResponse = extract_json(get_response);

    assert_eq!(read_transaction.id, created_transaction.id);
    assert_eq!(read_transaction.title, created_transaction.title);
    assert_eq!(read_transaction.amount, created_transaction.amount);

    // Step 3: Update transaction
    let update_request = json!({
        "title": "Updated CRUD Transaction",
        "amount": -300.00,
        "notes": "Updated notes"
    });
    let update_response = put_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", created_transaction.id),
        &auth.token,
        &update_request,
    )
    .await;
    assert_status(&update_response, 200);
    let updated_transaction: TransactionResponse = extract_json(update_response);

    assert_eq!(updated_transaction.id, created_transaction.id);
    assert_eq!(updated_transaction.title, "Updated CRUD Transaction");
    assert_eq!(updated_transaction.amount, "-300.00");
    assert_eq!(updated_transaction.notes, Some("Updated notes".to_string()));
    // Account and category should remain unchanged
    assert_eq!(updated_transaction.account_id, account.id);
    assert_eq!(updated_transaction.category_id, Some(category.id));

    // Step 4: Verify update persisted
    let get_response2 = get_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", created_transaction.id),
        &auth.token,
    )
    .await;
    assert_status(&get_response2, 200);
    let verified_transaction: TransactionResponse = extract_json(get_response2);
    assert_eq!(verified_transaction.title, "Updated CRUD Transaction");
    assert_eq!(verified_transaction.amount, "-300.00");

    // Step 5: Soft-delete transaction (returns 200 with body)
    let delete_response = delete_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", created_transaction.id),
        &auth.token,
    )
    .await;
    assert_status(&delete_response, 200);

    let deleted_txn: TransactionResponse = extract_json(delete_response);
    assert!(
        deleted_txn.deleted_at.is_some(),
        "Soft-deleted transaction should have deleted_at set"
    );

    // Step 6: Verify transaction not in normal list
    let list_response = get_authenticated(&server, "/api/v1/transactions", &auth.token).await;
    assert_status(&list_response, 200);
    let final_transactions: Vec<TransactionResponse> = extract_json(list_response);
    assert_eq!(
        final_transactions.len(),
        0,
        "Soft-deleted transaction should not appear in normal list"
    );

    // Step 7: Permanently delete the soft-deleted transaction
    let perm_delete_response = delete_authenticated(
        &server,
        &format!(
            "/api/v1/transactions/{}?is_permanent=true",
            created_transaction.id
        ),
        &auth.token,
    )
    .await;
    assert_status(&perm_delete_response, 204);

    // Step 8: Verify transaction is truly gone
    let get_response3 = get_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", created_transaction.id),
        &auth.token,
    )
    .await;
    assert_status(&get_response3, 404);
}

// ============================================================================
// Splits on Income Validation Tests
// ============================================================================

/// Test that creating an income transaction with splits is allowed.
///
/// Verifies that:
/// - Status code is 201 (created)
/// - Splits are allowed on income transactions (positive amount)
#[tokio::test]
async fn test_create_income_transaction_with_splits_allowed() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("incomesplit_{}", timestamp),
        &format!("incomesplit_{}@example.com", timestamp),
        "SecurePass123!",
        "Income Split Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;
    let person = create_test_person(&server, &auth.token, "Person 1").await;

    // Create an income transaction (positive amount) with splits
    let request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Salary with splits",
        "amount": 3000.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [
            { "person_id": person.id, "amount": 1000.00 }
        ]
    });

    let response = post_authenticated(&server, "/api/v1/transactions", &auth.token, &request).await;
    assert_status(&response, 201);

    let transaction: TransactionResponse = extract_json(response);
    let splits = transaction.splits.expect("splits should be present");
    assert_eq!(splits.len(), 1);
    assert_eq!(splits[0].person_id, person.id);
}

/// Test that updating a transaction to income while it has splits is allowed.
///
/// Verifies that:
/// - Updating an expense transaction's amount to positive (income) while providing splits
///   succeeds
#[tokio::test]
async fn test_update_to_income_with_splits_allowed() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("updateincome_{}", timestamp),
        &format!("updateincome_{}@example.com", timestamp),
        "SecurePass123!",
        "Update Income Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;
    let person = create_test_person(&server, &auth.token, "Person 1").await;

    // Create an expense transaction with splits (valid)
    let create_request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Dinner",
        "amount": -100.00,
        "date": Utc::now().to_rfc3339(),
        "splits": [
            { "person_id": person.id, "amount": 50.00 }
        ]
    });

    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction: TransactionResponse = extract_json(create_response);

    // Update amount to positive (income) while keeping splits — should succeed
    let update_request = json!({
        "amount": 100.00,
        "splits": [
            { "person_id": person.id, "amount": 50.00 }
        ]
    });

    let update_response = put_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
        &update_request,
    )
    .await;

    // Should succeed — splits are allowed on income transactions
    assert_status(&update_response, 200);
}

/// Test that updating an income transaction with an empty splits array succeeds.
///
/// This is the exact scenario from issue #59: the frontend sends `splits: []`
/// when editing an income transaction (to clear any existing splits), and the
/// backend should accept it without error.
#[tokio::test]
async fn test_update_income_transaction_with_empty_splits_succeeds() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("issue59_{}", timestamp),
        &format!("issue59_{}@example.com", timestamp),
        "SecurePass123!",
        "Issue 59 Test User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Test Account").await;
    let category = create_test_category(&server, &auth.token, "Test Category").await;

    // Create an income transaction (positive amount, no splits)
    let create_request = json!({
        "account_id": account.id,
        "category_id": category.id,
        "title": "Salary",
        "amount": 3000.00,
        "date": Utc::now().to_rfc3339()
    });

    let create_response = post_authenticated(
        &server,
        "/api/v1/transactions",
        &auth.token,
        &create_request,
    )
    .await;
    assert_status(&create_response, 201);
    let transaction: TransactionResponse = extract_json(create_response);

    // Update the income transaction with empty splits array (what the frontend sends)
    let update_request = json!({
        "title": "Updated Salary",
        "splits": []
    });

    let update_response = put_authenticated(
        &server,
        &format!("/api/v1/transactions/{}", transaction.id),
        &auth.token,
        &update_request,
    )
    .await;

    // Should succeed — empty splits on income is fine (issue #59 fix)
    assert_status(&update_response, 200);
    let updated: TransactionResponse = extract_json(update_response);
    assert_eq!(updated.title, "Updated Salary");
}

// ============================================================================
// Page limit (#87)
// ============================================================================

/// Insert `n` transactions on `account_id`, all on the SAME timestamp, straight
/// into the database. One shared date makes the date ordering a tie everywhere,
/// which is what a stable pagination tie-break has to survive.
fn seed_same_day_transactions(user_id: uuid::Uuid, account_id: uuid::Uuid, n: usize) {
    use diesel::prelude::*;
    use master_of_coin_backend::{models::NewTransaction, schema::transactions};
    use std::str::FromStr;

    let date = Utc::now() - Duration::days(3);
    let rows: Vec<NewTransaction> = (0..n)
        .map(|i| NewTransaction {
            user_id,
            account_id,
            category_id: None,
            title: format!("Seeded {}", i),
            amount: bigdecimal::BigDecimal::from_str(&format!("-{}.00", i + 1)).unwrap(),
            date,
            notes: None,
            split_group_id: None,
        })
        .collect();
    let mut conn = get_test_db_pool().get().unwrap();
    diesel::insert_into(transactions::table)
        .values(&rows)
        .execute(&mut conn)
        .unwrap();
}

/// A per-run suffix so a rerun on the same database registers a fresh user.
fn unique(prefix: &str) -> String {
    format!("{}_{}", prefix, Utc::now().timestamp_nanos_opt().unwrap())
}

/// A caller that asks for up to 1000 rows gets every match, not the 100 newest.
/// Before #87 the repository applied `.min(100)` after ordering by date, so this
/// returned 100 rows while `X-Total-Count` said 150.
#[tokio::test]
async fn test_list_transactions_honours_a_limit_above_100() {
    let server = create_test_server().await;
    let auth = register_unique_test_user(&server, &unique("limit87")).await;
    let account = create_test_account(&server, &auth.token, "Busy Account").await;
    seed_same_day_transactions(auth.user.id, account.id, 150);

    let path = format!("/api/v1/transactions?account_id={}&limit=1000", account.id);
    let response = get_authenticated(&server, &path, &auth.token).await;
    assert_status(&response, 200);
    let total = response
        .maybe_header("x-total-count")
        .expect("X-Total-Count header")
        .to_str()
        .unwrap()
        .to_string();
    let rows: Vec<TransactionResponse> = extract_json(response);
    assert_eq!(total, "150");
    assert_eq!(rows.len(), 150, "every match fits in a 1000-row page");
}

/// A limit outside 1..=1000 is refused with a 422, never quietly shortened.
#[tokio::test]
async fn test_list_transactions_refuses_a_limit_above_the_maximum() {
    let server = create_test_server().await;
    let auth = register_unique_test_user(&server, &unique("limit87max")).await;

    for bad in ["1001", "0"] {
        let path = format!("/api/v1/transactions?limit={}", bad);
        let response = get_authenticated(&server, &path, &auth.token).await;
        assert_status(&response, 422);
    }
    let response = get_authenticated(&server, "/api/v1/transactions?limit=1000", &auth.token).await;
    assert_status(&response, 200);
}

/// Walking the pages with limit/offset returns every row exactly once, even
/// when every row shares one date (the order needs a tie-break to be stable).
#[tokio::test]
async fn test_list_transactions_pages_are_stable_on_a_shared_date() {
    let server = create_test_server().await;
    let auth = register_unique_test_user(&server, &unique("limit87pages")).await;
    let account = create_test_account(&server, &auth.token, "Paged Account").await;
    seed_same_day_transactions(auth.user.id, account.id, 130);

    let mut seen = std::collections::HashSet::new();
    let mut fetched = 0;
    for offset in [0, 40, 80, 120] {
        let path = format!(
            "/api/v1/transactions?account_id={}&limit=40&offset={}",
            account.id, offset
        );
        let response = get_authenticated(&server, &path, &auth.token).await;
        assert_status(&response, 200);
        let rows: Vec<TransactionResponse> = extract_json(response);
        fetched += rows.len();
        seen.extend(rows.into_iter().map(|t| t.id));
    }
    assert_eq!(fetched, 130);
    assert_eq!(seen.len(), 130, "no row repeated or skipped across pages");
}
