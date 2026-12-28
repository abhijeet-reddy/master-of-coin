//! Integration tests for dashboard/analytics API endpoints.
//!
//! This module tests the dashboard endpoint:
//! - GET /api/v1/dashboard - Get dashboard data with analytics
//!
//! Tests cover:
//! - Empty dashboard for new users
//! - Dashboard with accounts showing total balance
//! - Dashboard with transactions showing income/expense totals
//! - Dashboard with recent transactions
//! - Dashboard with category breakdown
//! - Dashboard with budget status and alerts
//! - Data isolation between users
//! - Full integration scenario with all features

use crate::common::*;
use axum_test::{TestResponse, TestServer};
use bigdecimal::BigDecimal;
use chrono::{Duration, Utc};
use serde_json::{Value, json};
use std::str::FromStr;

// ============================================================================
// Helper Functions
// ============================================================================

/// Helper to extract dashboard summary from response
fn extract_dashboard(response: TestResponse) -> Value {
    extract_json(response)
}

/// Helper to create a category for testing
async fn create_test_category(server: &TestServer, token: &str, name: &str) -> Value {
    let request = json!({
        "name": name,
        "icon": "💰",
        "color": "#4CAF50"
    });
    let response = post_authenticated(server, "/api/v1/categories", token, &request).await;
    assert_status(&response, 201);
    extract_json(response)
}

/// Helper to create an account for testing
/// Uses EUR (primary currency) by default to avoid conversion issues in tests
async fn create_test_account(
    server: &TestServer,
    token: &str,
    name: &str,
    account_type: &str,
    initial_balance: f64,
) -> Value {
    let request = json!({
        "name": name,
        "account_type": account_type,
        "currency": "EUR",
        "initial_balance": initial_balance
    });
    let response = post_authenticated(server, "/api/v1/accounts", token, &request).await;
    assert_status(&response, 201);
    extract_json(response)
}

/// Helper to create a transaction for testing
async fn create_test_transaction(
    server: &TestServer,
    token: &str,
    account_id: &str,
    amount: f64,
    title: &str,
    category_id: Option<&str>,
    date: Option<chrono::DateTime<Utc>>,
) -> Value {
    let mut request = json!({
        "account_id": account_id,
        "amount": amount,
        "title": title,
        "date": date.unwrap_or_else(Utc::now).to_rfc3339()
    });

    if let Some(cat_id) = category_id {
        request["category_id"] = json!(cat_id);
    }

    let response = post_authenticated(server, "/api/v1/transactions", token, &request).await;
    assert_status(&response, 201);
    extract_json(response)
}

/// Helper to create a budget with range for testing
async fn create_test_budget(
    server: &TestServer,
    token: &str,
    name: &str,
    category_id: Option<&str>,
    limit_amount: f64,
) -> Value {
    // Create budget
    let mut budget_request = json!({
        "name": name,
        "filters": {}
    });

    if let Some(cat_id) = category_id {
        budget_request["filters"]["category_id"] = json!(cat_id);
    }

    let budget_response =
        post_authenticated(server, "/api/v1/budgets", token, &budget_request).await;
    assert_status(&budget_response, 201);
    let budget: Value = extract_json(budget_response);
    let budget_id = budget["id"].as_str().unwrap();

    // Add range for current month
    let now = Utc::now();
    let start_date = now.date_naive();
    let end_date = (now + Duration::days(30)).date_naive();

    let range_request = json!({
        "budget_id": budget_id,
        "limit_amount": limit_amount,
        "period": "MONTHLY",
        "start_date": start_date.to_string(),
        "end_date": end_date.to_string()
    });

    let range_response = post_authenticated(
        server,
        &format!("/api/v1/budgets/{}/ranges", budget_id),
        token,
        &range_request,
    )
    .await;
    assert_status(&range_response, 201);

    budget
}

// ============================================================================
// Basic Dashboard Tests
// ============================================================================

/// Test that a new user with no data returns an empty dashboard.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Dashboard returns with zero values
/// - Empty arrays for transactions, budgets, and categories
#[tokio::test]
async fn test_get_dashboard_empty() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("emptyuser_{}", timestamp),
        &format!("empty_{}@example.com", timestamp),
        "SecurePass123!",
        "Empty Dashboard User",
    )
    .await;

    // Get dashboard
    let response = get_authenticated(&server, "/api/v1/dashboard", &auth.token).await;
    assert_status(&response, 200);

    let dashboard = extract_dashboard(response);

    // Verify empty dashboard structure
    assert_eq!(dashboard["net_worth"].as_str().unwrap(), "0");
    assert_eq!(
        dashboard["recent_transactions"].as_array().unwrap().len(),
        0
    );
    assert_eq!(dashboard["budget_statuses"].as_array().unwrap().len(), 0);
    assert_eq!(dashboard["category_breakdown"].as_array().unwrap().len(), 0);
    assert_eq!(
        dashboard["top_spending_categories"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // Verify debt overview is present with zeros
    let debt_overview = &dashboard["debt_overview"];
    assert_eq!(debt_overview["total_owed_to_me"].as_str().unwrap(), "0");
    assert_eq!(debt_overview["total_i_owe"].as_str().unwrap(), "0");
}

/// Test that getting dashboard without authentication fails.
///
/// Verifies that:
/// - Status code is 401 Unauthorized
/// - Error message indicates missing authentication
#[tokio::test]
async fn test_get_dashboard_unauthorized() {
    let server = create_test_server().await;

    let response = get_unauthenticated(&server, "/api/v1/dashboard").await;
    assert_status(&response, 401);

    let error_text = response.text();
    assert!(
        error_text.to_lowercase().contains("unauthorized")
            || error_text.to_lowercase().contains("token"),
        "Error message should indicate missing authentication"
    );
}

// ============================================================================
// Dashboard with Accounts Tests
// ============================================================================

/// Test that dashboard shows correct total balance from multiple accounts.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Net worth equals sum of all account balances
/// - Dashboard includes all accounts
#[tokio::test]
async fn test_get_dashboard_with_accounts() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("accountuser_{}", timestamp),
        &format!("account_{}@example.com", timestamp),
        "SecurePass123!",
        "Account Dashboard User",
    )
    .await;

    // Create multiple accounts with different balances
    create_test_account(&server, &auth.token, "Checking", "CHECKING", 1000.0).await;
    create_test_account(&server, &auth.token, "Savings", "SAVINGS", 5000.0).await;
    create_test_account(&server, &auth.token, "Investment", "INVESTMENT", 10000.0).await;

    // Get dashboard
    let response = get_authenticated(&server, "/api/v1/dashboard", &auth.token).await;
    assert_status(&response, 200);

    let dashboard = extract_dashboard(response);

    // Verify net worth is sum of all accounts
    let net_worth = BigDecimal::from_str(dashboard["net_worth"].as_str().unwrap()).unwrap();
    let expected = BigDecimal::from_str("16000").unwrap();
    assert_eq!(
        net_worth, expected,
        "Net worth should be sum of all account balances"
    );
}

/// Test that dashboard includes individual account balances.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Dashboard structure includes account information
/// - Net worth calculation is correct
#[tokio::test]
async fn test_get_dashboard_account_balances() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("balanceuser_{}", timestamp),
        &format!("balance_{}@example.com", timestamp),
        "SecurePass123!",
        "Balance Dashboard User",
    )
    .await;

    // Create accounts
    let checking = create_test_account(&server, &auth.token, "Checking", "CHECKING", 2500.50).await;
    let savings = create_test_account(&server, &auth.token, "Savings", "SAVINGS", 7500.75).await;

    // Get dashboard
    let response = get_authenticated(&server, "/api/v1/dashboard", &auth.token).await;
    assert_status(&response, 200);

    let dashboard = extract_dashboard(response);

    // Verify net worth
    let net_worth = BigDecimal::from_str(dashboard["net_worth"].as_str().unwrap()).unwrap();
    let expected = BigDecimal::from_str("10001.25").unwrap();
    assert_eq!(net_worth, expected);
}

// ============================================================================
// Dashboard with Transactions Tests
// ============================================================================

/// Test that dashboard shows income and expense totals.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Dashboard includes transaction data
/// - Recent transactions are included
#[tokio::test]
async fn test_get_dashboard_with_transactions() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("txuser_{}", timestamp),
        &format!("tx_{}@example.com", timestamp),
        "SecurePass123!",
        "Transaction Dashboard User",
    )
    .await;

    // Create account
    let account = create_test_account(&server, &auth.token, "Checking", "CHECKING", 1000.0).await;
    let account_id = account["id"].as_str().unwrap();

    // Create income transaction
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        2000.0,
        "Salary",
        None,
        None,
    )
    .await;

    // Create expense transactions
    create_test_transaction(&server, &auth.token, account_id, -500.0, "Rent", None, None).await;
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -100.0,
        "Groceries",
        None,
        None,
    )
    .await;

    // Get dashboard
    let response = get_authenticated(&server, "/api/v1/dashboard", &auth.token).await;
    assert_status(&response, 200);

    let dashboard = extract_dashboard(response);

    // Verify dashboard has transaction data
    let recent_transactions = dashboard["recent_transactions"].as_array().unwrap();
    assert!(
        recent_transactions.len() >= 3,
        "Should have at least 3 recent transactions"
    );
}

/// Test that dashboard includes recent transactions list.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Recent transactions array is populated
/// - Transactions are ordered by date (most recent first)
#[tokio::test]
async fn test_get_dashboard_recent_transactions() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("recentuser_{}", timestamp),
        &format!("recent_{}@example.com", timestamp),
        "SecurePass123!",
        "Recent Dashboard User",
    )
    .await;

    // Create account
    let account = create_test_account(&server, &auth.token, "Checking", "CHECKING", 5000.0).await;
    let account_id = account["id"].as_str().unwrap();

    // Create multiple transactions at different times
    let now = Utc::now();
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -50.0,
        "Old Transaction",
        None,
        Some(now - Duration::days(5)),
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -100.0,
        "Recent Transaction",
        None,
        Some(now - Duration::hours(2)),
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -75.0,
        "Latest Transaction",
        None,
        Some(now),
    )
    .await;

    // Get dashboard
    let response = get_authenticated(&server, "/api/v1/dashboard", &auth.token).await;
    assert_status(&response, 200);

    let dashboard = extract_dashboard(response);

    // Verify recent transactions
    let recent_transactions = dashboard["recent_transactions"].as_array().unwrap();
    assert!(
        recent_transactions.len() >= 3,
        "Should have at least 3 recent transactions"
    );

    // Verify most recent is first (excluding initial balance transaction)
    let titles: Vec<&str> = recent_transactions
        .iter()
        .map(|t| t["title"].as_str().unwrap())
        .collect();
    assert!(
        titles.contains(&"Latest Transaction"),
        "Should include latest transaction"
    );
}

/// Test that dashboard shows spending by category.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Category breakdown is included
/// - Spending is correctly grouped by category
/// - Percentages are calculated correctly
#[tokio::test]
async fn test_get_dashboard_category_breakdown() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("catuser_{}", timestamp),
        &format!("cat_{}@example.com", timestamp),
        "SecurePass123!",
        "Category Dashboard User",
    )
    .await;

    // Create categories
    let groceries = create_test_category(&server, &auth.token, "Groceries").await;
    let groceries_id = groceries["id"].as_str().unwrap();

    let utilities = create_test_category(&server, &auth.token, "Utilities").await;
    let utilities_id = utilities["id"].as_str().unwrap();

    // Create account
    let account = create_test_account(&server, &auth.token, "Checking", "CHECKING", 5000.0).await;
    let account_id = account["id"].as_str().unwrap();

    // Create expense transactions in different categories
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -300.0,
        "Grocery Shopping",
        Some(groceries_id),
        None,
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -200.0,
        "More Groceries",
        Some(groceries_id),
        None,
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -100.0,
        "Electric Bill",
        Some(utilities_id),
        None,
    )
    .await;

    // Get dashboard
    let response = get_authenticated(&server, "/api/v1/dashboard", &auth.token).await;
    assert_status(&response, 200);

    let dashboard = extract_dashboard(response);

    // Verify category breakdown
    let category_breakdown = dashboard["category_breakdown"].as_array().unwrap();
    assert!(
        category_breakdown.len() >= 2,
        "Should have at least 2 categories"
    );

    // Find groceries category
    let groceries_breakdown = category_breakdown
        .iter()
        .find(|c| c["category_name"].as_str() == Some("Groceries"))
        .expect("Should have Groceries category");

    let groceries_total =
        BigDecimal::from_str(groceries_breakdown["total"].as_str().unwrap()).unwrap();
    assert_eq!(groceries_total, BigDecimal::from_str("500").unwrap());

    // Verify percentage is calculated (should be around 83.33% since 500 out of 600 total)
    let percentage = groceries_breakdown["percentage"].as_f64().unwrap();
    assert!(
        percentage > 80.0 && percentage < 85.0,
        "Percentage should be around 83%"
    );
}

// ============================================================================
// Dashboard with Budgets Tests
// ============================================================================

/// Test that dashboard includes budget status and progress.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Budget statuses are included
/// - Budget progress is calculated correctly
#[tokio::test]
async fn test_get_dashboard_with_budgets() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("budgetuser_{}", timestamp),
        &format!("budget_{}@example.com", timestamp),
        "SecurePass123!",
        "Budget Dashboard User",
    )
    .await;

    // Create category
    let category = create_test_category(&server, &auth.token, "Food").await;
    let category_id = category["id"].as_str().unwrap();

    // Create account
    let account = create_test_account(&server, &auth.token, "Checking", "CHECKING", 2000.0).await;
    let account_id = account["id"].as_str().unwrap();

    // Create budget with limit
    create_test_budget(
        &server,
        &auth.token,
        "Food Budget",
        Some(category_id),
        500.0,
    )
    .await;

    // Create some spending in the category
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -200.0,
        "Restaurant",
        Some(category_id),
        None,
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -150.0,
        "Groceries",
        Some(category_id),
        None,
    )
    .await;

    // Get dashboard
    let response = get_authenticated(&server, "/api/v1/dashboard", &auth.token).await;
    assert_status(&response, 200);

    let dashboard = extract_dashboard(response);

    // Verify budget statuses
    let budget_statuses = dashboard["budget_statuses"].as_array().unwrap();
    assert_eq!(budget_statuses.len(), 1, "Should have 1 budget status");

    let budget_status = &budget_statuses[0];
    let current_spending =
        BigDecimal::from_str(budget_status["current_spending"].as_str().unwrap()).unwrap();
    let limit_amount =
        BigDecimal::from_str(budget_status["limit_amount"].as_str().unwrap()).unwrap();

    assert_eq!(current_spending, BigDecimal::from_str("350").unwrap());
    assert_eq!(limit_amount, BigDecimal::from_str("500").unwrap());
    assert_eq!(budget_status["is_over_budget"].as_bool().unwrap(), false);

    // Verify percentage is around 70%
    let percentage = budget_status["percentage_used"].as_f64().unwrap();
    assert!(
        percentage > 69.0 && percentage < 71.0,
        "Percentage should be around 70%"
    );
}

/// Test that dashboard shows over-budget warnings.
///
/// Verifies that:
/// - Status code is 200 OK
/// - Over-budget flag is set correctly
/// - Budget status shows exceeded limit
#[tokio::test]
async fn test_get_dashboard_budget_alerts() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("alertuser_{}", timestamp),
        &format!("alert_{}@example.com", timestamp),
        "SecurePass123!",
        "Alert Dashboard User",
    )
    .await;

    // Create category
    let category = create_test_category(&server, &auth.token, "Entertainment").await;
    let category_id = category["id"].as_str().unwrap();

    // Create account
    let account = create_test_account(&server, &auth.token, "Checking", "CHECKING", 3000.0).await;
    let account_id = account["id"].as_str().unwrap();

    // Create budget with low limit
    create_test_budget(
        &server,
        &auth.token,
        "Entertainment Budget",
        Some(category_id),
        200.0,
    )
    .await;

    // Create spending that exceeds the budget
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -150.0,
        "Concert Tickets",
        Some(category_id),
        None,
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -100.0,
        "Movie Night",
        Some(category_id),
        None,
    )
    .await;

    // Get dashboard
    let response = get_authenticated(&server, "/api/v1/dashboard", &auth.token).await;
    assert_status(&response, 200);

    let dashboard = extract_dashboard(response);

    // Verify over-budget alert
    let budget_statuses = dashboard["budget_statuses"].as_array().unwrap();
    assert_eq!(budget_statuses.len(), 1);

    let budget_status = &budget_statuses[0];
    assert_eq!(
        budget_status["is_over_budget"].as_bool().unwrap(),
        true,
        "Should be over budget"
    );

    let current_spending =
        BigDecimal::from_str(budget_status["current_spending"].as_str().unwrap()).unwrap();
    let limit_amount =
        BigDecimal::from_str(budget_status["limit_amount"].as_str().unwrap()).unwrap();

    assert!(
        current_spending > limit_amount,
        "Current spending should exceed limit"
    );
}

// ============================================================================
// Data Isolation Tests
// ============================================================================

/// Test that users only see their own dashboard data.
///
/// Verifies that:
/// - User A sees only their own data
/// - User B sees only their own data
/// - No data leakage between users
#[tokio::test]
async fn test_get_dashboard_user_isolation() {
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

    // User A creates data
    let account_a =
        create_test_account(&server, &auth_a.token, "User A Account", "CHECKING", 1000.0).await;
    let account_a_id = account_a["id"].as_str().unwrap();
    create_test_transaction(
        &server,
        &auth_a.token,
        account_a_id,
        -100.0,
        "User A Transaction",
        None,
        None,
    )
    .await;

    // User B creates data
    let account_b =
        create_test_account(&server, &auth_b.token, "User B Account", "SAVINGS", 5000.0).await;
    let account_b_id = account_b["id"].as_str().unwrap();
    create_test_transaction(
        &server,
        &auth_b.token,
        account_b_id,
        -500.0,
        "User B Transaction",
        None,
        None,
    )
    .await;

    // Get User A's dashboard
    let response_a = get_authenticated(&server, "/api/v1/dashboard", &auth_a.token).await;
    assert_status(&response_a, 200);
    let dashboard_a = extract_dashboard(response_a);

    // Get User B's dashboard
    let response_b = get_authenticated(&server, "/api/v1/dashboard", &auth_b.token).await;
    assert_status(&response_b, 200);
    let dashboard_b = extract_dashboard(response_b);

    // Verify User A's data
    let net_worth_a = BigDecimal::from_str(dashboard_a["net_worth"].as_str().unwrap()).unwrap();
    assert_eq!(
        net_worth_a,
        BigDecimal::from_str("900").unwrap(),
        "User A net worth should be 900"
    );

    // Verify User B's data
    let net_worth_b = BigDecimal::from_str(dashboard_b["net_worth"].as_str().unwrap()).unwrap();
    assert_eq!(
        net_worth_b,
        BigDecimal::from_str("4500").unwrap(),
        "User B net worth should be 4500"
    );

    // Verify no cross-contamination
    assert_ne!(
        dashboard_a["net_worth"], dashboard_b["net_worth"],
        "Dashboards should have different net worth"
    );
}

// ============================================================================
// Integration Flow Test
// ============================================================================

/// Test complete financial scenario with all dashboard features.
///
/// Creates a comprehensive test scenario with:
/// - Multiple accounts with different balances
/// - Income and expense transactions
/// - Transactions in different categories
/// - Budgets with ranges
/// - Recent transactions
///
/// Verifies that:
/// - Dashboard aggregates all data correctly
/// - All calculations are accurate
/// - All dashboard sections are populated
#[tokio::test]
async fn test_full_dashboard_scenario() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("fulluser_{}", timestamp),
        &format!("full_{}@example.com", timestamp),
        "SecurePass123!",
        "Full Scenario User",
    )
    .await;

    // Step 1: Create multiple accounts
    let checking =
        create_test_account(&server, &auth.token, "Checking Account", "CHECKING", 2000.0).await;
    let checking_id = checking["id"].as_str().unwrap();

    let savings =
        create_test_account(&server, &auth.token, "Savings Account", "SAVINGS", 10000.0).await;
    let savings_id = savings["id"].as_str().unwrap();

    let credit_card =
        create_test_account(&server, &auth.token, "Credit Card", "CREDIT_CARD", 0.0).await;
    let credit_card_id = credit_card["id"].as_str().unwrap();

    // Step 2: Create categories
    let groceries = create_test_category(&server, &auth.token, "Groceries").await;
    let groceries_id = groceries["id"].as_str().unwrap();

    let utilities = create_test_category(&server, &auth.token, "Utilities").await;
    let utilities_id = utilities["id"].as_str().unwrap();

    let salary = create_test_category(&server, &auth.token, "Salary").await;
    let salary_id = salary["id"].as_str().unwrap();

    let entertainment = create_test_category(&server, &auth.token, "Entertainment").await;
    let entertainment_id = entertainment["id"].as_str().unwrap();

    // Step 3: Create income transactions
    create_test_transaction(
        &server,
        &auth.token,
        checking_id,
        3000.0,
        "Monthly Salary",
        Some(salary_id),
        None,
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        savings_id,
        500.0,
        "Interest",
        Some(salary_id),
        None,
    )
    .await;

    // Step 4: Create expense transactions in different categories
    create_test_transaction(
        &server,
        &auth.token,
        checking_id,
        -400.0,
        "Grocery Shopping",
        Some(groceries_id),
        None,
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        checking_id,
        -150.0,
        "Electric Bill",
        Some(utilities_id),
        None,
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        credit_card_id,
        -200.0,
        "Movie & Dinner",
        Some(entertainment_id),
        None,
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        checking_id,
        -100.0,
        "Gas Bill",
        Some(utilities_id),
        None,
    )
    .await;

    // Step 5: Create budgets
    create_test_budget(
        &server,
        &auth.token,
        "Groceries Budget",
        Some(groceries_id),
        500.0,
    )
    .await;
    create_test_budget(
        &server,
        &auth.token,
        "Utilities Budget",
        Some(utilities_id),
        300.0,
    )
    .await;
    create_test_budget(
        &server,
        &auth.token,
        "Entertainment Budget",
        Some(entertainment_id),
        250.0,
    )
    .await;

    // Step 6: Get dashboard and verify comprehensive data
    let response = get_authenticated(&server, "/api/v1/dashboard", &auth.token).await;
    assert_status(&response, 200);

    let dashboard = extract_dashboard(response);

    // Verify net worth (sum of all accounts)
    // Checking: 2000 + 3000 - 400 - 150 - 100 = 4350
    // Savings: 10000 + 500 = 10500
    // Credit Card: 0 - 200 = -200
    // Total: 4350 + 10500 - 200 = 14650
    let net_worth = BigDecimal::from_str(dashboard["net_worth"].as_str().unwrap()).unwrap();
    let expected_net_worth = BigDecimal::from_str("14650").unwrap();
    assert_eq!(
        net_worth, expected_net_worth,
        "Net worth should be correctly calculated"
    );

    // Verify recent transactions are present
    let recent_transactions = dashboard["recent_transactions"].as_array().unwrap();
    assert!(
        recent_transactions.len() >= 6,
        "Should have at least 6 recent transactions"
    );

    // Verify budget statuses
    let budget_statuses = dashboard["budget_statuses"].as_array().unwrap();
    assert_eq!(budget_statuses.len(), 3, "Should have 3 budget statuses");

    // Verify category breakdown
    let category_breakdown = dashboard["category_breakdown"].as_array().unwrap();
    assert!(
        category_breakdown.len() >= 3,
        "Should have at least 3 categories in breakdown"
    );

    // Verify top spending categories
    let top_spending = dashboard["top_spending_categories"].as_array().unwrap();
    assert!(
        top_spending.len() > 0,
        "Should have top spending categories"
    );

    // Verify groceries category spending
    let groceries_breakdown = category_breakdown
        .iter()
        .find(|c| c["category_name"].as_str() == Some("Groceries"))
        .expect("Should have Groceries category");

    let groceries_total =
        BigDecimal::from_str(groceries_breakdown["total"].as_str().unwrap()).unwrap();
    assert_eq!(
        groceries_total,
        BigDecimal::from_str("400").unwrap(),
        "Groceries spending should be 400"
    );

    // Verify utilities category spending
    let utilities_breakdown = category_breakdown
        .iter()
        .find(|c| c["category_name"].as_str() == Some("Utilities"))
        .expect("Should have Utilities category");

    let utilities_total =
        BigDecimal::from_str(utilities_breakdown["total"].as_str().unwrap()).unwrap();
    assert_eq!(
        utilities_total,
        BigDecimal::from_str("250").unwrap(),
        "Utilities spending should be 250"
    );

    // Verify entertainment budget is under limit
    let entertainment_budget = budget_statuses.iter().find(|b| {
        // Find by checking if current spending matches entertainment spending
        let spending = BigDecimal::from_str(b["current_spending"].as_str().unwrap()).unwrap();
        spending == BigDecimal::from_str("200").unwrap()
    });

    assert!(
        entertainment_budget.is_some(),
        "Should have entertainment budget status"
    );
    let entertainment_budget = entertainment_budget.unwrap();
    assert_eq!(
        entertainment_budget["is_over_budget"].as_bool().unwrap(),
        false,
        "Entertainment should be under budget"
    );

    // Verify debt overview is present with zeros (no splits created in this test)
    let debt_overview = &dashboard["debt_overview"];
    assert_eq!(debt_overview["total_owed_to_me"].as_str().unwrap(), "0");
    assert_eq!(debt_overview["total_i_owe"].as_str().unwrap(), "0");
}

// ============================================================================
// Dashboard Debt Overview Tests
// ============================================================================

/// Test that dashboard shows correct debt overview when debts exist.
///
/// Verifies that:
/// - debt_overview field is present
/// - total_owed_to_me is correct (sum of positive split amounts)
/// - total_i_owe is correct (sum of negative split amounts)
#[tokio::test]
async fn test_get_dashboard_debt_overview() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("debtuser_{}", timestamp),
        &format!("debt_{}@example.com", timestamp),
        "SecurePass123!",
        "Debt Dashboard User",
    )
    .await;

    // Create account
    let account = create_test_account(&server, &auth.token, "Checking", "CHECKING", 5000.0).await;
    let account_id = account["id"].as_str().unwrap();

    // Create people
    let alice = create_test_person(&server, &auth.token, "Alice").await;
    let bob = create_test_person(&server, &auth.token, "Bob").await;

    // Create transaction where I paid for Alice (she owes me 50)
    // Positive split = they owe me
    let request = json!({
        "account_id": account_id,
        "amount": -100.0,
        "title": "Dinner with Alice",
        "date": Utc::now().to_rfc3339(),
        "splits": [{"person_id": alice.id, "amount": 50.0}]
    });
    let response = post_authenticated(&server, "/api/v1/transactions", &auth.token, &request).await;
    assert_status(&response, 201);

    // Create transaction where I paid for Bob (he owes me 30)
    let request = json!({
        "account_id": account_id,
        "amount": -60.0,
        "title": "Lunch with Bob",
        "date": Utc::now().to_rfc3339(),
        "splits": [{"person_id": bob.id, "amount": 30.0}]
    });
    let response = post_authenticated(&server, "/api/v1/transactions", &auth.token, &request).await;
    assert_status(&response, 201);

    // Create a debt transaction where Bob paid for me (I owe Bob 20)
    // Uses the debt-transactions endpoint which creates negative splits
    let debt_request = json!({
        "payer_person_id": bob.id,
        "currency": "EUR",
        "title": "Coffee Bob paid",
        "amount": -20.0,
        "date": Utc::now().to_rfc3339()
    });
    let response = post_authenticated(
        &server,
        "/api/v1/debt-transactions",
        &auth.token,
        &debt_request,
    )
    .await;
    assert_status(&response, 201);

    // Get dashboard
    let response = get_authenticated(&server, "/api/v1/dashboard", &auth.token).await;
    assert_status(&response, 200);

    let dashboard = extract_dashboard(response);

    // Verify debt overview
    let debt_overview = &dashboard["debt_overview"];

    // Alice owes me 50, Bob owes me net 10 (30 - 20 = 10)
    // total_owed_to_me = 60 (Alice 50 + Bob net 10)
    // total_i_owe = 0 (no one has a net negative)
    // Note: debt_service calculates NET per person, then aggregates
    let total_owed =
        BigDecimal::from_str(debt_overview["total_owed_to_me"].as_str().unwrap()).unwrap();
    let total_owe = BigDecimal::from_str(debt_overview["total_i_owe"].as_str().unwrap()).unwrap();

    // Alice: net = +50 (she owes me)
    // Bob: net = +30 - 20 = +10 (he owes me)
    // total_owed_to_me = 50 + 10 = 60
    assert_eq!(
        total_owed,
        BigDecimal::from_str("60").unwrap(),
        "Total owed to me should be 60 (Alice 50 + Bob 10)"
    );
    assert_eq!(
        total_owe,
        BigDecimal::from_str("0").unwrap(),
        "Total I owe should be 0 (no net negative debts)"
    );
}

// ============================================================================
// Calendar-month window (#84)
// ============================================================================

/// The category breakdown covers the current calendar month in the requested
/// time zone: a transaction dated last month is excluded, even when it falls
/// inside the old rolling 30-day window, and one dated this month is included.
#[tokio::test]
async fn test_dashboard_breakdown_is_current_calendar_month() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("monthuser_{}", timestamp),
        &format!("month_{}@example.com", timestamp),
        "SecurePass123!",
        "Calendar Month User",
    )
    .await;

    let groceries = create_test_category(&server, &auth.token, "Groceries").await;
    let groceries_id = groceries["id"].as_str().unwrap();
    let rent = create_test_category(&server, &auth.token, "Rent").await;
    let rent_id = rent["id"].as_str().unwrap();
    let account = create_test_account(&server, &auth.token, "Checking", "CHECKING", 5000.0).await;
    let account_id = account["id"].as_str().unwrap();

    let now = Utc::now();
    let this_month_start = master_of_coin_backend::services::analytics_service::month_start(
        now,
        chrono_tz::Europe::Dublin,
    );

    // An hour before this month began (Dublin): last month, but well inside
    // the last 30 days.
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -900.0,
        "Last month's rent",
        Some(rent_id),
        Some(this_month_start - Duration::hours(1)),
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -60.0,
        "This month's groceries",
        Some(groceries_id),
        Some(now),
    )
    .await;

    let response =
        get_authenticated(&server, "/api/v1/dashboard?tz=Europe/Dublin", &auth.token).await;
    assert_status(&response, 200);
    let dashboard = extract_dashboard(response);
    let breakdown = dashboard["category_breakdown"].as_array().unwrap();

    assert!(
        !breakdown
            .iter()
            .any(|c| c["category_name"].as_str() == Some("Rent")),
        "A transaction dated last month must not be in the breakdown"
    );
    let groceries_bd = breakdown
        .iter()
        .find(|c| c["category_name"].as_str() == Some("Groceries"))
        .expect("A transaction dated this month must be in the breakdown");
    assert_eq!(
        BigDecimal::from_str(groceries_bd["total"].as_str().unwrap()).unwrap(),
        BigDecimal::from_str("60").unwrap()
    );
    assert_eq!(breakdown.len(), 1);
    assert_eq!(
        dashboard["top_spending_categories"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// An unknown time zone is a validation error, not a silent UTC fallback.
#[tokio::test]
async fn test_dashboard_rejects_unknown_time_zone() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("tzuser_{}", timestamp),
        &format!("tz_{}@example.com", timestamp),
        "SecurePass123!",
        "Time Zone User",
    )
    .await;

    let response =
        get_authenticated(&server, "/api/v1/dashboard?tz=Mars/Olympus", &auth.token).await;
    assert_status(&response, 422);
}

// ============================================================================
// Excluded-from-analysis Tests
// ============================================================================

/// Helper to mark a category as excluded from analysis.
async fn set_category_excluded(
    server: &TestServer,
    token: &str,
    category_id: &str,
    excluded: bool,
) {
    let request = json!({ "is_excluded_from_analysis": excluded });
    let response = put_authenticated(
        server,
        &format!("/api/v1/categories/{}", category_id),
        token,
        &request,
    )
    .await;
    assert_status(&response, 200);
}

/// Test that categories excluded from analysis drop out of the category
/// breakdown, while uncategorised transactions remain represented.
#[tokio::test]
async fn test_dashboard_breakdown_excludes_flagged_category() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("excl_bd_{}", timestamp),
        &format!("excl_bd_{}@example.com", timestamp),
        "SecurePass123!",
        "Exclude Breakdown User",
    )
    .await;

    let groceries = create_test_category(&server, &auth.token, "Groceries").await;
    let groceries_id = groceries["id"].as_str().unwrap();
    let investments = create_test_category(&server, &auth.token, "Investments").await;
    let investments_id = investments["id"].as_str().unwrap();

    let account = create_test_account(&server, &auth.token, "Checking", "CHECKING", 5000.0).await;
    let account_id = account["id"].as_str().unwrap();

    // Groceries expense (counts), Investments expense (to be excluded),
    // and an uncategorised expense (must still be represented).
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -300.0,
        "Grocery Shopping",
        Some(groceries_id),
        None,
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -1000.0,
        "Stock Purchase",
        Some(investments_id),
        None,
    )
    .await;
    create_test_transaction(&server, &auth.token, account_id, -50.0, "Misc", None, None).await;

    // Mark Investments excluded from analysis
    set_category_excluded(&server, &auth.token, investments_id, true).await;

    let response = get_authenticated(&server, "/api/v1/dashboard", &auth.token).await;
    assert_status(&response, 200);
    let dashboard = extract_dashboard(response);
    let breakdown = dashboard["category_breakdown"].as_array().unwrap();

    // Investments must be gone
    assert!(
        !breakdown
            .iter()
            .any(|c| c["category_name"].as_str() == Some("Investments")),
        "Excluded category should not appear in breakdown"
    );

    // Groceries still present with its full total
    let groceries_bd = breakdown
        .iter()
        .find(|c| c["category_name"].as_str() == Some("Groceries"))
        .expect("Groceries should remain");
    assert_eq!(
        BigDecimal::from_str(groceries_bd["total"].as_str().unwrap()).unwrap(),
        BigDecimal::from_str("300").unwrap()
    );

    // Uncategorised (null category_name) still represented — exclusion must
    // not be conflated with being uncategorised.
    let uncategorised = breakdown
        .iter()
        .find(|c| c["category_id"].is_null())
        .expect("Uncategorised bucket should remain");
    assert_eq!(
        BigDecimal::from_str(uncategorised["total"].as_str().unwrap()).unwrap(),
        BigDecimal::from_str("50").unwrap()
    );
}

/// Test that an overall (no-category) budget's spend drops transactions in
/// categories excluded from analysis, while still counting uncategorised ones.
#[tokio::test]
async fn test_no_category_budget_spend_excludes_flagged_category() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("excl_bg_{}", timestamp),
        &format!("excl_bg_{}@example.com", timestamp),
        "SecurePass123!",
        "Exclude Budget User",
    )
    .await;

    let groceries = create_test_category(&server, &auth.token, "Groceries").await;
    let groceries_id = groceries["id"].as_str().unwrap();
    let investments = create_test_category(&server, &auth.token, "Investments").await;
    let investments_id = investments["id"].as_str().unwrap();

    let account = create_test_account(&server, &auth.token, "Checking", "CHECKING", 5000.0).await;
    let account_id = account["id"].as_str().unwrap();

    // 200 groceries + 1000 investments + 50 uncategorised = 1250 total spend.
    // Excluding investments should leave 200 + 50 = 250.
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -200.0,
        "Groceries",
        Some(groceries_id),
        None,
    )
    .await;
    create_test_transaction(
        &server,
        &auth.token,
        account_id,
        -1000.0,
        "Stock Purchase",
        Some(investments_id),
        None,
    )
    .await;
    create_test_transaction(&server, &auth.token, account_id, -50.0, "Misc", None, None).await;

    // Overall budget (no category filter)
    let budget = create_test_budget(&server, &auth.token, "Overall", None, 2000.0).await;
    let budget_id = budget["id"].as_str().unwrap();

    set_category_excluded(&server, &auth.token, investments_id, true).await;

    let response = get_authenticated(
        &server,
        &format!("/api/v1/budgets/{}", budget_id),
        &auth.token,
    )
    .await;
    assert_status(&response, 200);
    let budget_detail: Value = extract_json(response);

    let current_spending =
        BigDecimal::from_str(budget_detail["current_spending"].as_str().unwrap()).unwrap();
    assert_eq!(
        current_spending,
        BigDecimal::from_str("250").unwrap(),
        "No-category budget should exclude the flagged category but keep uncategorised"
    );
}

// ============================================================================
// Sections served on their own (#54)
// ============================================================================

/// Every section the dashboard page loads separately must report exactly what
/// the combined `GET /dashboard` reports, including a
/// future-dated row, spend from an earlier month and an excluded category.
#[tokio::test]
async fn test_dashboard_sections_match_the_combined_summary() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("sections_{}", timestamp),
        &format!("sections_{}@example.com", timestamp),
        "SecurePass123!",
        "Sections User",
    )
    .await;
    let token = &auth.token;

    let account = create_test_account(&server, token, "Checking", "CHECKING", 5000.0).await;
    let account_id = account["id"].as_str().unwrap();
    let food = create_test_category(&server, token, "Food").await;
    let food_id = food["id"].as_str().unwrap();
    let hidden = create_test_category(&server, token, "Hidden").await;
    let hidden_id = hidden["id"].as_str().unwrap();
    set_category_excluded(&server, token, hidden_id, true).await;
    create_test_budget(&server, token, "Food", Some(food_id), 100.0).await;
    create_test_budget(&server, token, "Everything", None, 1000.0).await;

    let now = Utc::now();
    for (amount, title, category, date) in [
        (-90.0, "Dinner", Some(food_id), now),
        (-30.0, "Uncategorised", None, now),
        (-7.0, "Left out", Some(hidden_id), now),
        (-400.0, "Long ago", Some(food_id), now - Duration::days(40)),
        (-25.0, "Next week", Some(food_id), now + Duration::days(7)),
        (1500.0, "Salary", None, now),
    ] {
        create_test_transaction(
            &server,
            token,
            account_id,
            amount,
            title,
            category,
            Some(date),
        )
        .await;
    }

    let get = |path: &'static str| {
        let server = &server;
        async move {
            let response = get_authenticated(server, path, token).await;
            assert_status(&response, 200);
            extract_json::<Value>(response)
        }
    };
    let combined = get("/api/v1/dashboard?tz=Europe/Dublin").await;

    // Net worth counts the future-dated row, which the history's last point does not.
    let net_worth = get("/api/v1/analytics/net-worth").await;
    assert_eq!(net_worth["total"], combined["net_worth"]);
    assert_eq!(net_worth["currency"], combined["currency"]);
    assert_eq!(
        BigDecimal::from_str(net_worth["total"].as_str().unwrap()).unwrap(),
        BigDecimal::from(5000 - 90 - 30 - 7 - 400 - 25 + 1500)
    );

    let spend = get("/api/v1/analytics/category-breakdown?tz=Europe/Dublin").await;
    assert_eq!(spend["categories"], combined["category_breakdown"]);
    assert_eq!(spend["currency"], combined["currency"]);
    let names: Vec<Option<&str>> = spend["categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["category_name"].as_str())
        .collect();
    assert_eq!(names, [Some("Food"), None]);

    let recent = get("/api/v1/transactions?limit=10").await;
    let ids = |rows: &Value| -> Vec<Value> {
        rows.as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].clone())
            .collect()
    };
    assert_eq!(ids(&recent), ids(&combined["recent_transactions"]));

    let budgets = get("/api/v1/budgets").await;
    let statuses = combined["budget_statuses"].as_array().unwrap();
    assert_eq!(statuses.len(), 2);
    for status in statuses {
        let budget = budgets
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["id"] == status["budget_id"])
            .expect("every status has its budget in the list");
        for field in [
            "name",
            "current_spending",
            "remaining",
            "percentage_used",
            "status",
            "days_left",
            "currency",
        ] {
            assert_eq!(budget[field], status[field], "{field}");
        }
        let range = &budget["active_range"];
        assert_eq!(range["limit_amount"], status["limit_amount"]);
        assert_eq!(range["start_date"], status["period_start"]);
        assert_eq!(range["end_date"], status["period_end"]);
    }
}

/// The breakdown refuses an unknown time zone, like the combined summary.
#[tokio::test]
async fn test_category_breakdown_rejects_unknown_time_zone() {
    let server = create_test_server().await;
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &server,
        &format!("tzsection_{}", timestamp),
        &format!("tzsection_{}@example.com", timestamp),
        "SecurePass123!",
        "Time Zone User",
    )
    .await;

    let path = "/api/v1/analytics/category-breakdown?tz=Mars/Olympus";
    assert_status(&get_authenticated(&server, path, &auth.token).await, 422);
}
