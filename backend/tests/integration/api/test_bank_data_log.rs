//! A bank data answer that can't be read leaves none of the user's bank data in the log,
//! in the browser or on the sync job (#406).
//!
//! The real provider asks a fake TrueLayer on localhost for its data.

use crate::common::*;
use crate::test_bank_token_log::{connection, user_with_account};
use crate::test_split_groups::splitpro_replies::CapturedLog;
use axum::{Router, http::Uri, response::IntoResponse};
use chrono::{Duration, Utc};
use master_of_coin_backend::{
    errors::ApiError,
    models::bank_provider::PendingStatus,
    services::{
        bank_provider::{
            BankProvider, BankProviderError, BankProviders, TrueLayerEnvironment, TrueLayerProvider,
        },
        bank_sync_service,
    },
    types::BankProviderType,
};
use serde_json::json;
use std::sync::Arc;
use tracing::Level;

/// The account number the unreadable answers hold.
const SECRET: &str = "IE64SECRET40600099";

/// The provider, asking a TrueLayer that answers `endpoint` (the end of its path) with
/// `body` and everything else with good data.
async fn truelayer_answering(endpoint: &'static str, body: String) -> TrueLayerProvider {
    let answer = move |uri: Uri| async move {
        let path = uri.path();
        if path.ends_with(endpoint) {
            return body;
        }
        let results = match path.rsplit('/').next().unwrap() {
            "balance" => json!([{ "current": 10.5, "currency": "EUR" }]),
            "transactions" => json!([{
                "transaction_id": "t-1",
                "description": "Coffee",
                "amount": -3.2,
                "currency": "EUR",
                "timestamp": Utc::now().to_rfc3339(),
                "transaction_type": "DEBIT",
            }]),
            _ => json!([]),
        };
        json!({ "results": results }).to_string()
    };
    let app = Router::new().fallback(answer);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let data_url = format!("http://{}/data/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    TrueLayerProvider::new(
        reqwest::Client::new(),
        "client-id".to_string(),
        "client-secret".to_string(),
        TrueLayerEnvironment::Sandbox,
    )
    .with_data_base_url(data_url)
}

fn providers(provider: TrueLayerProvider) -> BankProviders {
    BankProviders::from([(BankProviderType::TrueLayer, Arc::new(provider) as _)])
}

/// Successful answers that hold the account number but can't be read.
fn unreadable_answers() -> [String; 3] {
    [
        // Not JSON.
        format!("account_number={SECRET}"),
        // A value of the wrong type, which serde quotes in its message.
        json!({ "results": SECRET }).to_string(),
        // The fields every answer needs are missing.
        json!({ "results": [{ "iban": SECRET }] }).to_string(),
    ]
}

/// The error names the answer and the place, and holds nothing from its body.
fn assert_only_the_place(text: &str, what: &str) {
    let reason = format!("TrueLayer's {what} answer could not be read (line 1, column ");
    assert!(text.contains(&reason), "{text}");
    assert!(!text.contains(SECRET), "{text}");
}

/// What the browser is sent for `error`.
async fn shown(error: ApiError) -> String {
    let body = error.into_response().into_body();
    let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn test_no_unreadable_data_answer_puts_its_body_in_the_error() {
    fn check<T: std::fmt::Debug>(result: Result<T, BankProviderError>, what: &str) {
        let error = result.unwrap_err();
        assert!(!error.is_retryable(), "asking again gives the same answer");
        assert_only_the_place(&error.to_string(), what);
    }

    for body in unreadable_answers() {
        let fake = |endpoint| truelayer_answering(endpoint, body.clone());
        let (from, to) = (Utc::now() - Duration::days(7), Utc::now());

        let bank = fake("/accounts").await;
        check(bank.fetch_accounts("a").await, "accounts");
        let bank = fake("/transactions").await;
        let settled = bank.fetch_transactions("a", "ext-1", from, to).await;
        check(settled, "transactions");
        let bank = fake("/pending").await;
        let pending = bank.fetch_pending_transactions("a", "ext-1").await;
        check(pending, "pending payments");
        let bank = fake("/balance").await;
        check(bank.fetch_balance("a", "ext-1").await, "balance");
    }

    // Any JSON will do for `/me`: only the consent's end is looked up in it.
    let [not_json, ..] = unreadable_answers();
    let bank = truelayer_answering("/me", not_json).await;
    check(bank.fetch_consent_expiry("a").await, "consent");
}

#[tokio::test]
async fn test_an_unreadable_balance_or_account_list_is_not_logged_or_shown() {
    let (user, account_id) = user_with_account("bank406balance").await;
    let pool = get_test_db_pool();
    let record = connection(user.user_id, account_id, Duration::hours(1)).await;

    for body in unreadable_answers() {
        let banks = providers(truelayer_answering("/balance", body.clone()).await);
        let (log, _guard) = CapturedLog::start(Level::TRACE);
        let result = bank_sync_service::fetch_balance(&pool, &banks, &record).await;
        let answer = shown(result.unwrap_err()).await;
        assert!(answer.contains("Failed to fetch balance: "), "{answer}");
        assert_only_the_place(&answer, "balance");
        assert_only_the_place(&log.text(), "balance");
        drop(_guard);

        let banks = providers(truelayer_answering("/accounts", body).await);
        let (log, _guard) = CapturedLog::start(Level::TRACE);
        let result = bank_sync_service::fetch_external_accounts(&banks, &record).await;
        let answer = shown(result.unwrap_err()).await;
        assert!(answer.contains("Failed to fetch accounts: "), "{answer}");
        assert_only_the_place(&answer, "accounts");
        assert_only_the_place(&log.text(), "accounts");
    }
}

#[tokio::test]
async fn test_unreadable_transactions_fail_the_sync_without_their_body() {
    let (user, account_id) = user_with_account("bank406sync").await;
    let pool = get_test_db_pool();
    let record = connection(user.user_id, account_id, Duration::hours(1)).await;

    for body in unreadable_answers() {
        let banks = providers(truelayer_answering("/transactions", body).await);
        let (log, _guard) = CapturedLog::start(Level::TRACE);
        let result = bank_sync_service::sync_bank_transactions(
            &pool,
            &banks,
            user.user_id,
            record.id,
            None,
            None,
        );
        let error = result.await.unwrap_err();

        // What the worker stores on the failed job.
        let stored = bank_sync_service::job_error_message(&error);
        assert_only_the_place(&stored, "transactions");
        assert_only_the_place(&shown(error).await, "transactions");
        assert_only_the_place(&log.text(), "transactions");
    }
}

/// These answers are extras: the sync goes on without them and only logs why.
#[tokio::test]
async fn test_a_sync_that_goes_on_without_an_unreadable_answer_logs_none_of_it() {
    let (user, account_id) = user_with_account("bank406extras").await;
    let pool = get_test_db_pool();
    let record = connection(user.user_id, account_id, Duration::hours(1)).await;

    for (endpoint, what) in [
        ("/balance", "balance"),
        ("/pending", "pending payments"),
        ("/me", "consent"),
    ] {
        let [not_json, ..] = unreadable_answers();
        let banks = providers(truelayer_answering(endpoint, not_json).await);
        let (log, _guard) = CapturedLog::start(Level::TRACE);
        let report = bank_sync_service::sync_bank_transactions(
            &pool,
            &banks,
            user.user_id,
            record.id,
            None,
            None,
        )
        .await
        .unwrap();

        assert_only_the_place(&log.text(), what);
        assert_eq!(report.transactions.len(), 1, "{endpoint}");
        assert_eq!(report.balance.is_none(), endpoint == "/balance");
        assert_eq!(
            report.pending_status == Some(PendingStatus::Failed),
            endpoint == "/pending"
        );
    }
}
