//! Connecting Splitwise keeps the access token out of the log and the browser (#387).
//!
//! The code is exchanged with a fake Splitwise on localhost. An error's text is what the
//! callback logs and sends to the browser.

use super::splitpro_replies::CapturedLog;
use super::*;
use axum::{Router, http::StatusCode, routing::post};
use master_of_coin_backend::services::splitwise_oauth::{
    SplitwiseOAuth, SplitwiseOAuthError, SplitwiseTokens,
};
use tracing::Level;

const TOKEN: &str = "secret-access-token-387";

/// Exchange a code with a Splitwise that gives this answer. Returns the result and
/// everything logged meanwhile, at every level.
async fn exchange(
    status: StatusCode,
    body: String,
) -> (Result<SplitwiseTokens, SplitwiseOAuthError>, String) {
    let app = Router::new().route(
        "/oauth/token",
        post(move || async move { (status, body.clone()) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token_url = format!("http://{}/oauth/token", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let oauth = SplitwiseOAuth::new(
        reqwest::Client::new(),
        "client-id".to_string(),
        "client-secret".to_string(),
        "http://localhost/callback".to_string(),
    )
    .with_token_url(token_url);

    let (log, _guard) = CapturedLog::start(Level::TRACE);
    let result = oauth.exchange_code_for_tokens("code".to_string()).await;
    (result, log.text())
}

/// The log has the status, so it was captured, and no token.
fn assert_logs_status_only(log: &str, status: &str) {
    assert!(
        log.contains(&format!("Splitwise token response: HTTP {status}\n")),
        "{log}"
    );
    assert!(!log.contains(TOKEN), "{log}");
}

#[tokio::test]
async fn test_connecting_splitwise_keeps_the_token_out_of_the_log() {
    let body = json!({ "access_token": TOKEN, "token_type": "bearer", "expires_in": 3600 });

    let (result, log) = exchange(StatusCode::OK, body.to_string()).await;

    assert_eq!(result.unwrap().access_token, TOKEN);
    assert_logs_status_only(&log, "200 OK");
}

#[tokio::test]
async fn test_a_refused_code_keeps_the_answer_out_of_the_log_and_the_error() {
    let body = json!({ "error": "invalid_grant", "access_token": TOKEN });

    let (result, log) = exchange(StatusCode::BAD_REQUEST, body.to_string()).await;

    let error = result.unwrap_err();
    assert!(
        matches!(error, SplitwiseOAuthError::OAuthError(_)),
        "{error}"
    );
    assert!(error.to_string().contains("HTTP 400"), "{error}");
    assert!(!error.to_string().contains(TOKEN), "{error}");
    assert_logs_status_only(&log, "400 Bad Request");
}

#[tokio::test]
async fn test_an_unreadable_token_answer_keeps_it_out_of_the_log_and_the_error() {
    let answers = [
        // Not JSON.
        format!("access_token={TOKEN}"),
        // A field is missing.
        json!({ "access_token": TOKEN }).to_string(),
        // A value of the wrong type, which serde quotes in its message.
        json!({ "access_token": "a", "token_type": "bearer", "expires_in": TOKEN }).to_string(),
    ];
    for body in answers {
        let (result, log) = exchange(StatusCode::OK, body.clone()).await;

        let error = result.unwrap_err();
        assert!(
            matches!(error, SplitwiseOAuthError::InvalidResponse(_)),
            "{body}: {error}"
        );
        assert!(!error.to_string().contains(TOKEN), "{error}");
        assert_logs_status_only(&log, "200 OK");
    }
}
