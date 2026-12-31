//! Connecting a bank and refreshing its token keep the tokens out of the log and the
//! browser, also when TrueLayer's answer can't be read (#399).
//!
//! The real provider asks a fake TrueLayer on localhost for its tokens.

use crate::common::*;
use crate::test_split_groups::splitpro_replies::CapturedLog;
use axum::{Router, response::IntoResponse, routing::post};
use chrono::{Duration, Utc};
use master_of_coin_backend::{
    errors::ApiError,
    models::bank_provider::BankProviderRecord,
    repositories,
    services::{
        bank_provider::{BankProvider, BankProviders, TrueLayerEnvironment, TrueLayerProvider},
        bank_sync_service,
    },
    types::BankProviderType,
    utils::encryption,
};
use serde_json::json;
use std::sync::Arc;
use tracing::Level;
use uuid::Uuid;

const ACCESS: &str = "secret-access-token-399";
const REFRESH: &str = "secret-refresh-token-399";

/// The provider, asking a TrueLayer that answers every token request with `body`.
async fn truelayer_answering(body: String) -> TrueLayerProvider {
    let app = Router::new().route("/connect/token", post(move || async move { body.clone() }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token_url = format!("http://{}/connect/token", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    TrueLayerProvider::new(
        reqwest::Client::new(),
        "client-id".to_string(),
        "client-secret".to_string(),
        TrueLayerEnvironment::Sandbox,
    )
    .with_token_url(token_url)
}

/// Successful answers that hold the tokens but can't be read.
fn unreadable_answers() -> [String; 3] {
    [
        // Not JSON.
        format!("access_token={ACCESS}&refresh_token={REFRESH}"),
        // The access token is missing.
        json!({ "token": ACCESS, "refresh_token": REFRESH }).to_string(),
        // A value of the wrong type, which serde quotes in its message.
        json!({ "access_token": "a", "refresh_token": REFRESH, "expires_in": ACCESS }).to_string(),
    ]
}

/// The error was logged after `logged`, and neither the log nor the answer sent to the
/// browser holds a token.
async fn assert_no_token(error: ApiError, log: &CapturedLog, logged: &str) {
    let response = error.into_response();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let answer = String::from_utf8(bytes.to_vec()).unwrap();
    let log = log.text();

    let reason = "TrueLayer's token answer could not be read (line 1, column ";
    assert!(answer.contains(reason), "{answer}");
    assert!(
        log.contains(&format!(
            "{logged}: Invalid response from provider: {reason}"
        )),
        "{log}"
    );
    for text in [&answer, &log] {
        assert!(!text.contains(ACCESS), "{text}");
        assert!(!text.contains(REFRESH), "{text}");
    }
}

/// A user with an account. The user is deleted when the guard is dropped.
pub(crate) async fn user_with_account(name: &str) -> (UserCleanup, Uuid) {
    let server = create_test_server().await;
    let auth = register_unique_test_user(&server, name).await;
    let cleanup = UserCleanup {
        pool: get_test_db_pool(),
        user_id: auth.user.id,
    };
    let account = create_test_account(&server, &auth.token, "Current").await;
    (cleanup, account.id)
}

/// A connection linked to the bank account `ext-1`. Its access token expires after
/// `expires_in`; once that has passed, its next use refreshes the token.
pub(crate) async fn connection(
    user_id: Uuid,
    account_id: Uuid,
    expires_in: Duration,
) -> BankProviderRecord {
    let pool = get_test_db_pool();
    let creds = json!({
        "access_token": "old-access",
        "refresh_token": "old-refresh",
        "token_expires_at": (Utc::now() + expires_in).to_rfc3339(),
    });
    let encrypted = encryption::encrypt_credentials(&creds).unwrap();
    let record = bank_sync_service::store_connection(&pool, user_id, account_id, json!(encrypted))
        .await
        .unwrap();
    repositories::bank_provider::update_external_account_id(&pool, record.id, "ext-1")
        .await
        .unwrap()
}

#[tokio::test]
async fn test_an_unreadable_token_answer_on_connect_leaves_no_token() {
    let (user, account_id) = user_with_account("bank399connect").await;
    let pool = get_test_db_pool();

    for body in unreadable_answers() {
        let provider = truelayer_answering(body).await;

        let (log, _guard) = CapturedLog::start(Level::TRACE);
        let error = bank_sync_service::complete_oauth_callback(
            &pool,
            &provider,
            user.user_id,
            account_id,
            "code",
            "http://localhost/callback",
        )
        .await
        .unwrap_err();

        assert_no_token(error, &log, "TrueLayer token exchange failed").await;
    }
    let stored = repositories::bank_provider::find_by_account_id(&pool, account_id)
        .await
        .unwrap();
    assert!(stored.is_none(), "nothing is connected");
}

#[tokio::test]
async fn test_an_unreadable_token_answer_on_refresh_leaves_no_token() {
    let (user, account_id) = user_with_account("bank399refresh").await;
    let pool = get_test_db_pool();
    let record = connection(user.user_id, account_id, Duration::hours(-1)).await;

    for body in unreadable_answers() {
        let provider = truelayer_answering(body).await;
        let providers =
            BankProviders::from([(BankProviderType::TrueLayer, Arc::new(provider) as _)]);

        let (log, _guard) = CapturedLog::start(Level::TRACE);
        let error = bank_sync_service::fetch_balance(&pool, &providers, &record)
            .await
            .unwrap_err();

        assert_no_token(error, &log, "Failed to refresh token").await;
    }
}

#[tokio::test]
async fn test_a_good_token_answer_is_read_and_not_logged() {
    let body = json!({
        "access_token": ACCESS,
        "refresh_token": REFRESH,
        "expires_in": 3600,
        "token_type": "Bearer",
    });
    let provider = truelayer_answering(body.to_string()).await;

    let (log, _guard) = CapturedLog::start(Level::TRACE);
    let connected = provider.exchange_code("code", "http://localhost/callback");
    let connected = connected.await.unwrap();
    let refreshed = provider.refresh_token("old-refresh").await.unwrap();

    for tokens in [connected, refreshed] {
        assert_eq!(tokens.access_token, ACCESS);
        assert_eq!(tokens.refresh_token.as_deref(), Some(REFRESH));
        assert!(tokens.expires_at.unwrap() > Utc::now() + Duration::minutes(55));
    }
    let log = log.text();
    assert!(log.contains("TrueLayer token response: HTTP 200"), "{log}");
    assert!(!log.contains(ACCESS), "{log}");
    assert!(!log.contains(REFRESH), "{log}");
}
