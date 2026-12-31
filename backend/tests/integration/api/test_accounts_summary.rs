//! `GET /accounts/summary`: balances converted and summed by the server (#28), and
//! `GET /exchange-rates/into`: the same rates for the web app to convert with (#297).

use super::v2_helpers::*;
use crate::common::*;
use async_trait::async_trait;
use axum_test::TestServer;
use bigdecimal::BigDecimal;
use master_of_coin_backend::errors::ApiError;
use master_of_coin_backend::services::exchange_rate_service::ExchangeRateProvider;
use master_of_coin_backend::types::CurrencyCode;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PATH: &str = "/api/v1/accounts/summary";

/// Into EUR: GBP is worth 1.25 and INR 0.01. USD has no rate, and JPY never answers.
struct FixedRates;

#[async_trait]
impl ExchangeRateProvider for FixedRates {
    async fn get_exchange_rates(
        &self,
        base: CurrencyCode,
    ) -> Result<HashMap<CurrencyCode, BigDecimal>, ApiError> {
        let to_eur = match base {
            CurrencyCode::Gbp => "1.25",
            CurrencyCode::Inr => "0.01",
            CurrencyCode::Jpy => std::future::pending().await,
            _ => return Err(ApiError::Internal),
        };
        Ok(HashMap::from([(CurrencyCode::Eur, dec_str(to_eur))]))
    }
}

async fn server() -> TestServer {
    create_test_server_with_state(|state| state.exchange_rate_provider = Arc::new(FixedRates)).await
}

async fn account_with(
    server: &TestServer,
    token: &str,
    (name, account_type, currency, balance): (&str, &str, &str, f64),
) -> String {
    let account = create_account(server, token, name, account_type, currency).await;
    let id = str_of(&account, "id").to_string();
    let now = chrono::Utc::now().to_rfc3339();
    create_tx(server, token, &id, balance, &now, None).await;
    id
}

async fn summary(server: &TestServer, token: &str) -> Value {
    let response = get_authenticated(server, PATH, token).await;
    assert_status(&response, 200);
    extract_json(response)
}

fn row<'a>(summary: &'a Value, id: &str) -> &'a Value {
    let rows = summary["accounts"].as_array().unwrap();
    rows.iter().find(|a| a["id"] == json!(id)).unwrap()
}

fn type_total(summary: &Value, account_type: &str) -> Option<BigDecimal> {
    let rows = summary["by_type"].as_array().unwrap();
    rows.iter()
        .find(|t| t["account_type"] == json!(account_type))
        .map(|t| dec(t, "total"))
}

#[tokio::test]
async fn test_accounts_summary_converts_and_sums() {
    let server = server().await;
    let user = new_user(&server, "sum").await;
    let token = user.token();
    account_with(&server, token, ("Everyday", "CHECKING", "EUR", 100.10)).await;
    let uk = account_with(&server, token, ("Monzo", "CHECKING", "GBP", 80.0)).await;
    account_with(&server, token, ("Deposit", "SAVINGS", "INR", 5000.0)).await;
    account_with(&server, token, ("Visa", "CREDIT_CARD", "GBP", -20.0)).await;
    let old = account_with(&server, token, ("Old", "SAVINGS", "EUR", 7.0)).await;
    let path = format!("/api/v1/accounts/{old}/archive");
    assert_status(
        &post_authenticated(&server, &path, token, &json!({})).await,
        200,
    );

    let s = summary(&server, token).await;
    assert_eq!(s["currency"], json!("EUR"));
    // 100.10 + 80 * 1.25 + 5000 * 0.01 + 7 archived
    assert_eq!(dec(&s, "assets"), dec_str("257.10"));
    assert_eq!(dec(&s, "liabilities"), dec_str("-25"));
    assert_eq!(dec(&s, "net"), dec_str("232.10"));
    assert_eq!(s["missing_rates"], json!([]));

    // Per type, archived accounts are left out.
    assert_eq!(type_total(&s, "CHECKING"), Some(dec_str("200.10")));
    assert_eq!(type_total(&s, "SAVINGS"), Some(dec_str("50")));
    assert_eq!(type_total(&s, "CREDIT_CARD"), Some(dec_str("-25")));
    assert_eq!(type_total(&s, "CASH"), None);

    // Each row is the account as GET /accounts returns it, plus its conversion.
    assert_eq!(s["accounts"].as_array().unwrap().len(), 5);
    let monzo = row(&s, &uk);
    assert_eq!(monzo["name"], json!("Monzo"));
    assert_eq!(monzo["balance"], json!(80.0));
    assert_eq!(dec(monzo, "converted_balance"), dec_str("100"));
    assert_eq!(dec(monzo, "rate"), dec_str("1.25"));
    assert!(row(&s, &old)["archived_at"].is_string());

    let response = get_authenticated(&server, "/api/v1/analytics/net-worth", token).await;
    let net_worth: Value = extract_json(response);
    assert_eq!(dec(&net_worth, "total"), dec(&s, "net"));
}

#[tokio::test]
async fn test_accounts_summary_leaves_out_accounts_without_a_rate() {
    let server = server().await;
    let user = new_user(&server, "sumrate").await;
    let token = user.token();
    account_with(&server, token, ("Everyday", "CHECKING", "EUR", 100.0)).await;
    account_with(&server, token, ("Monzo", "CHECKING", "GBP", 80.0)).await;
    let us = account_with(&server, token, ("Dollars", "CASH", "USD", 60.0)).await;
    let jp = account_with(&server, token, ("Yen", "CASH", "JPY", 9000.0)).await;

    // The rate service never answers for JPY; the web app gives up after 10 seconds.
    let started = Instant::now();
    let s = summary(&server, token).await;
    assert!(started.elapsed() < Duration::from_secs(9));

    assert_eq!(s["missing_rates"], json!(["JPY", "USD"]));
    assert_eq!(dec(&s, "net"), dec_str("200"));
    assert_eq!(type_total(&s, "CASH"), Some(dec_str("0")));
    for id in [&us, &jp] {
        assert_eq!(row(&s, id)["converted_balance"], Value::Null);
        assert_eq!(row(&s, id)["rate"], Value::Null);
    }
    assert_eq!(row(&s, &us)["balance"], json!(60.0));
}

#[tokio::test]
async fn test_accounts_summary_holds_only_the_users_own_accounts() {
    let server = server().await;
    let owner = new_user(&server, "sumown").await;
    let other = new_user(&server, "sumother").await;
    account_with(&server, owner.token(), ("Mine", "CASH", "EUR", 10.0)).await;

    let s = summary(&server, other.token()).await;
    assert_eq!(s["accounts"], json!([]));
    assert_eq!(s["by_type"], json!([]));
    assert_eq!(dec(&s, "net"), dec_str("0"));
}

/// As the real rate service does, each table is rounded on its own: 1 / 0.8511 is
/// 1.17495, not the 1.175 a pound buys.
struct RoundedTables;

#[async_trait]
impl ExchangeRateProvider for RoundedTables {
    async fn get_exchange_rates(
        &self,
        base: CurrencyCode,
    ) -> Result<HashMap<CurrencyCode, BigDecimal>, ApiError> {
        let (to, rate) = match base {
            CurrencyCode::Eur => (CurrencyCode::Gbp, "0.8511"),
            CurrencyCode::Gbp => (CurrencyCode::Eur, "1.175"),
            _ => return Err(ApiError::Internal),
        };
        Ok(HashMap::from([(to, dec_str(rate))]))
    }
}

async fn rates_response(server: &TestServer, token: &str, query: &str) -> axum_test::TestResponse {
    get_authenticated(
        server,
        &format!("/api/v1/exchange-rates/into{query}"),
        token,
    )
    .await
}

#[tokio::test]
async fn test_rates_into_are_the_ones_the_summary_uses() {
    let server = create_test_server_with_state(|state| {
        state.exchange_rate_provider = Arc::new(RoundedTables)
    })
    .await;
    let user = new_user(&server, "into").await;
    let token = user.token();
    let uk = account_with(&server, token, ("Monzo", "CHECKING", "GBP", 1500.0)).await;

    let response = rates_response(&server, token, "").await;
    assert_status(&response, 200);
    let into: Value = extract_json(response);
    assert_eq!(into["currency"], json!("EUR"));
    assert_eq!(dec(&into["rates"], "GBP"), dec_str("1.175"));

    let s = summary(&server, token).await;
    assert_eq!(dec(row(&s, &uk), "rate"), dec(&into["rates"], "GBP"));
    assert_eq!(dec(row(&s, &uk), "converted_balance"), dec_str("1762.5"));

    let into: Value = extract_json(rates_response(&server, token, "?currency=GBP").await);
    assert_eq!(into["currency"], json!("GBP"));
    assert_eq!(dec(&into["rates"], "EUR"), dec_str("0.8511"));
}

#[tokio::test]
async fn test_rates_into_lists_currencies_without_a_rate() {
    let server = server().await;
    let user = new_user(&server, "intomiss").await;
    let token = user.token();

    // JPY never answers, which must not hold the others back for long.
    let started = Instant::now();
    let response = rates_response(&server, token, "").await;
    assert!(started.elapsed() < Duration::from_secs(9));
    assert_status(&response, 200);
    let into: Value = extract_json(response);
    assert_eq!(into["rates"], json!({"GBP": "1.25", "INR": "0.01"}));
    assert_eq!(into["missing"], json!(["USD", "JPY", "AUD", "CAD"]));

    // No rate at all is an error, so the client can offer a retry.
    let response = rates_response(&server, token, "?currency=GBP").await;
    assert_status(&response, 500);
    assert_status(&rates_response(&server, token, "?currency=XYZ").await, 400);
    let path = "/api/v1/exchange-rates/into";
    assert_status(&get_unauthenticated(&server, path).await, 401);
}

#[tokio::test]
async fn test_totals_come_in_the_currency_a_request_names() {
    let server = create_test_server_with_state(|state| {
        state.exchange_rate_provider = Arc::new(RoundedTables)
    })
    .await;
    let user = new_user(&server, "named").await;
    let token = user.token();
    let get = async |path: &str| -> Value {
        let response = get_authenticated(&server, &format!("/api/v1{path}"), token).await;
        assert_status(&response, 200);
        extract_json(response)
    };
    let eur = account_with(&server, token, ("Everyday", "CHECKING", "EUR", 100.0)).await;
    let uk = account_with(&server, token, ("Monzo", "CHECKING", "GBP", 1500.0)).await;
    let now = chrono::Utc::now().to_rfc3339();
    create_tx(&server, token, &eur, -10.0, &now, None).await;
    create_tx(&server, token, &uk, -50.0, &now, None).await;

    // Pounds stay as they are. Going through euros would make 1450 of them 1450.06.
    let net = dec_str("1526.599"); // 1450 + 90 * 0.8511
    let spend = dec_str("58.51"); // 50 + 10 * 0.8511, to the penny

    let s = get("/accounts/summary?currency=GBP").await;
    assert_eq!(s["currency"], json!("GBP"));
    assert_eq!(dec(&s, "net"), net);
    assert_eq!(dec(row(&s, &uk), "converted_balance"), dec_str("1450"));
    assert_eq!(dec(row(&s, &eur), "rate"), dec_str("0.8511"));

    let total = get("/analytics/net-worth?currency=GBP").await;
    assert_eq!(total["currency"], json!("GBP"));
    assert_eq!(dec(&total, "total"), net);

    let history = get("/analytics/net-worth-history?currency=GBP").await;
    let last = history.as_array().unwrap().last().unwrap().clone();
    assert_eq!(dec(&last, "total"), dec_str("1526.60"));

    let months = get("/analytics/monthly?months=1&currency=GBP").await;
    assert_eq!(dec(&months[0], "spend"), spend);
    let days = get("/analytics/spending-trend?currency=GBP").await;
    let last = days.as_array().unwrap().last().unwrap().clone();
    assert_eq!(dec(&last, "amount"), spend);
    let categories = get("/analytics/category-breakdown?currency=GBP").await;
    assert_eq!(categories["currency"], json!("GBP"));
    assert_eq!(
        dec(&categories["categories"][0], "total"),
        dec_str("58.511")
    );

    // It is a view: nothing is saved, and a request without it answers as before.
    assert_eq!(get("/preferences").await["default_currency"], json!("EUR"));
    assert_eq!(get("/accounts/summary").await["currency"], json!("EUR"));
    let total = get("/analytics/net-worth").await;
    assert_eq!(dec(&total, "total"), dec_str("1793.75")); // 90 + 1450 * 1.175
}

#[tokio::test]
async fn test_totals_refuse_an_unknown_currency() {
    let server = server().await;
    let user = new_user(&server, "unknowncur").await;
    for path in [
        "accounts/summary",
        "analytics/net-worth",
        "analytics/net-worth-history",
        "analytics/monthly",
        "analytics/spending-trend",
        "analytics/category-breakdown",
    ] {
        let url = format!("/api/v1/{path}?currency=XYZ");
        assert_status(&get_authenticated(&server, &url, user.token()).await, 400);
    }
}
