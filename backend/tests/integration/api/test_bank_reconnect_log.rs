//! A reconnect answer that holds no readable link leaves none of its body in the log, and
//! the user still gets the normal connect link (#411).
//!
//! The real provider asks a fake TrueLayer on localhost for the reconnect link.

use crate::common::*;
use crate::test_bank_token_log::{connection, user_with_account};
use crate::test_split_groups::splitpro_replies::CapturedLog;
use axum::{Router, routing::post};
use chrono::Duration;
use master_of_coin_backend::{
    repositories,
    services::{
        bank_provider::{TrueLayerEnvironment, TrueLayerProvider},
        bank_sync_service,
    },
};
use serde_json::json;
use tracing::Level;
use uuid::Uuid;

/// Part of the consent link the answers hold.
const SECRET: &str = "secret-consent-link-411";
const REDIRECT: &str = "http://localhost/callback";

/// The provider, asking a TrueLayer that answers every reconnect request with `body`.
async fn truelayer_answering(body: String) -> TrueLayerProvider {
    let app = Router::new().route("/v1/reauthuri", post(move || async move { body.clone() }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let reauth_url = format!("http://{}/v1/reauthuri", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    TrueLayerProvider::new(
        reqwest::Client::new(),
        "client-id".to_string(),
        "client-secret".to_string(),
        TrueLayerEnvironment::Sandbox,
    )
    .with_reauth_url(reauth_url)
}

/// A user whose bank connection has expired, so reconnecting asks for a reconnect link.
async fn user_with_expired_connection(name: &str) -> (UserCleanup, Uuid) {
    let (user, account_id) = user_with_account(name).await;
    let record = connection(user.user_id, account_id, Duration::hours(1)).await;
    let pool = get_test_db_pool();
    let expired =
        repositories::bank_provider::deactivate(&pool, record.id, record.credentials_version);
    assert!(expired.await.unwrap());
    (user, account_id)
}

#[tokio::test]
async fn test_an_unreadable_reconnect_answer_is_not_logged_and_the_connect_flow_is_used() {
    let (user, account_id) = user_with_expired_connection("bank411unreadable").await;
    let pool = get_test_db_pool();
    let link = format!("https://bank.example/{SECRET}");
    let not_read = "TrueLayer's reconnect answer could not be read (line 1, column ";
    let no_link = "TrueLayer's reconnect answer held no link";

    for (body, reason) in [
        // Not JSON.
        (format!("result={link}"), not_read),
        // A value of the wrong type.
        (json!({ "result": { "uri": link } }).to_string(), not_read),
        // A string in place of the whole answer, which serde quotes in its message.
        (json!(link).to_string(), not_read),
        // The link has another name.
        (json!({ "uri": link }).to_string(), no_link),
        // The link is empty.
        (json!({ "result": "", "uri": link }).to_string(), no_link),
    ] {
        let provider = truelayer_answering(body).await;

        let (log, _guard) = CapturedLog::start(Level::TRACE);
        let (url, state) =
            bank_sync_service::auth_url_for(&pool, &provider, user.user_id, account_id, REDIRECT)
                .await
                .unwrap();

        let log = log.text();
        assert!(
            log.contains(&format!(
                "Reauth link not available for account {account_id}, using the connect flow: \
                 Invalid response from provider: {reason}"
            )),
            "{log}"
        );
        assert!(!log.contains(SECRET), "{log}");

        let connect = "https://auth.truelayer-sandbox.com/?response_type=code&client_id=client-id&";
        assert!(url.starts_with(connect), "{url}");
        assert!(
            url.contains(&format!("&state={}&", urlencoding::encode(&state))),
            "{url}"
        );
    }
}

#[tokio::test]
async fn test_a_good_reconnect_answer_gives_the_link_and_is_not_logged() {
    let (user, account_id) = user_with_expired_connection("bank411good").await;
    let pool = get_test_db_pool();
    let link = format!("https://bank.example/{SECRET}");
    let provider = truelayer_answering(json!({ "result": link }).to_string()).await;

    let (log, _guard) = CapturedLog::start(Level::TRACE);
    let (url, _) =
        bank_sync_service::auth_url_for(&pool, &provider, user.user_id, account_id, REDIRECT)
            .await
            .unwrap();

    assert_eq!(url, link);
    let log = log.text();
    assert!(!log.contains(SECRET), "{log}");
}
