//! #124: a create that timed out on the client must be safe to resend.
//!
//! `POST /transactions` takes an optional `Idempotency-Key`. A second request with the
//! same key returns the transaction the first one created (200, `Idempotent-Replayed`)
//! and writes nothing, including when it arrives while the first is still running.

use crate::common::*;
use axum_test::{TestResponse, TestServer};
use chrono::Utc;
use diesel::prelude::*;
use master_of_coin_backend::{
    models::{
        AuthResponse, CreateTransactionRequest, TransactionResponse, transaction::NewTransaction,
    },
    repositories,
    schema::transactions,
    services::transaction_service,
};
use serde_json::{Value, json};
use std::str::FromStr;
use uuid::Uuid;

const PATH: &str = "/api/v1/transactions";

async fn post_with_key(server: &TestServer, token: &str, key: &str, body: &Value) -> TestResponse {
    server
        .post(PATH)
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("Idempotency-Key", key.to_string())
        .json(body)
        .await
}

async fn fixture(server: &TestServer, tag: &str) -> (AuthResponse, Uuid) {
    let ts = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        server,
        &format!("idem_{tag}_{ts}"),
        &format!("idem_{tag}_{ts}@example.com"),
        "SecurePass123!",
        "Idempotency User",
    )
    .await;
    let account = create_test_account(server, &auth.token, "Idem Account").await;
    (auth, account.id)
}

fn body(account_id: Uuid, title: &str) -> Value {
    json!({
        "account_id": account_id,
        "title": title,
        "amount": -12.34,
        "date": Utc::now().to_rfc3339(),
    })
}

fn count_titled(user_id: Uuid, title: &str) -> i64 {
    let mut conn = get_test_db_pool().get().unwrap();
    transactions::table
        .filter(transactions::user_id.eq(user_id))
        .filter(transactions::title.eq(title))
        .count()
        .get_result(&mut conn)
        .unwrap()
}

/// The #124 symptom: the first POST committed but its answer was lost, and the user
/// pressed Save again. The retry must not create a second transaction.
#[tokio::test]
async fn test_resent_create_with_same_key_returns_the_first_transaction() {
    let server = create_test_server().await;
    let (auth, account_id) = fixture(&server, "resend").await;
    let key = Uuid::new_v4().to_string();
    let request = body(account_id, "Groceries resent");

    let first = post_with_key(&server, &auth.token, &key, &request).await;
    assert_status(&first, 201);
    assert!(first.headers().get("idempotent-replayed").is_none());
    let first: TransactionResponse = extract_json(first);

    let second = post_with_key(&server, &auth.token, &key, &request).await;
    assert_status(&second, 200);
    assert_eq!(
        second
            .headers()
            .get("idempotent-replayed")
            .and_then(|v| v.to_str().ok()),
        Some("true")
    );
    let second: TransactionResponse = extract_json(second);

    assert_eq!(second.id, first.id, "the retry answers with the first row");
    assert_eq!(second.amount, "-12.34");
    assert_eq!(
        count_titled(auth.user.id, "Groceries resent"),
        1,
        "a resent create must not store a duplicate"
    );
}

/// A new key is a new transaction; a request without a key behaves as before.
#[tokio::test]
async fn test_different_keys_and_no_key_each_create() {
    let server = create_test_server().await;
    let (auth, account_id) = fixture(&server, "distinct").await;
    let request = body(account_id, "Coffee twice");

    let a = post_with_key(&server, &auth.token, &Uuid::new_v4().to_string(), &request).await;
    let b = post_with_key(&server, &auth.token, &Uuid::new_v4().to_string(), &request).await;
    assert_status(&a, 201);
    assert_status(&b, 201);
    let c = post_authenticated(&server, PATH, &auth.token, &request).await;
    let d = post_authenticated(&server, PATH, &auth.token, &request).await;
    assert_status(&c, 201);
    assert_status(&d, 201);

    assert_eq!(count_titled(auth.user.id, "Coffee twice"), 4);
}

/// Keys are scoped per user: another user's key can never return someone else's row.
#[tokio::test]
async fn test_same_key_for_two_users_is_independent() {
    let server = create_test_server().await;
    let (alice, alice_account) = fixture(&server, "alice").await;
    let (bob, bob_account) = fixture(&server, "bob").await;
    let key = Uuid::new_v4().to_string();

    let a = post_with_key(
        &server,
        &alice.token,
        &key,
        &body(alice_account, "Shared key"),
    )
    .await;
    let b = post_with_key(&server, &bob.token, &key, &body(bob_account, "Shared key")).await;
    assert_status(&a, 201);
    assert_status(&b, 201);
    let a: TransactionResponse = extract_json(a);
    let b: TransactionResponse = extract_json(b);
    assert_ne!(a.id, b.id);
    assert_eq!(b.user_id, bob.user.id);
}

#[tokio::test]
async fn test_malformed_key_is_rejected_without_writing() {
    let server = create_test_server().await;
    let (auth, account_id) = fixture(&server, "badkey").await;
    let too_long = "k".repeat(256);

    let response = post_with_key(
        &server,
        &auth.token,
        &too_long,
        &body(account_id, "Bad key"),
    )
    .await;
    assert_status(&response, 400);
    let response = post_with_key(
        &server,
        &auth.token,
        "has space",
        &body(account_id, "Bad key"),
    )
    .await;
    assert_status(&response, 400);
    assert_eq!(count_titled(auth.user.id, "Bad key"), 0);
}

/// The slow-server case itself: the retry arrives while the first create is still
/// uncommitted. It must wait for it and replay it, not write a second row.
#[tokio::test]
async fn test_retry_during_an_uncommitted_first_create_replays_it() {
    let server = create_test_server().await;
    let (auth, account_id) = fixture(&server, "race").await;
    let user_id = auth.user.id;
    let key = Uuid::new_v4().to_string();
    let title = "Taxi in flight";

    // The "first request": insert the row and claim the key, then hold the DB
    // transaction open, as a server stalled before answering would.
    let (claimed_tx, claimed_rx) = std::sync::mpsc::channel::<Uuid>();
    let first_key = key.clone();
    let first = std::thread::spawn(move || {
        let mut conn = get_test_db_pool().get().unwrap();
        conn.transaction::<Uuid, master_of_coin_backend::errors::ApiError, _>(|c| {
            let row = repositories::transaction::create_transaction_conn(
                c,
                NewTransaction {
                    user_id,
                    account_id,
                    category_id: None,
                    title: title.to_string(),
                    amount: bigdecimal::BigDecimal::from_str("-12.34").unwrap(),
                    date: Utc::now(),
                    notes: None,
                    split_group_id: None,
                },
            )?;
            assert!(repositories::transaction::claim_idempotency_key_conn(
                c, user_id, &first_key, row.id
            )?);
            claimed_tx.send(row.id).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1500));
            Ok(row.id)
        })
        .unwrap()
    });
    let first_id = tokio::task::spawn_blocking(move || claimed_rx.recv().unwrap())
        .await
        .unwrap();

    // The retry, with the first still uncommitted.
    let request: CreateTransactionRequest =
        serde_json::from_value(body(account_id, title)).unwrap();
    let retried = transaction_service::create_transaction_idempotent(
        &get_test_db_pool(),
        user_id,
        request,
        Some(key),
    )
    .await
    .expect("the retry succeeds once the first commits");
    assert_eq!(first.join().unwrap(), first_id);

    assert!(retried.replayed, "the retry must replay, not create");
    assert_eq!(retried.transaction.id, first_id);
    assert_eq!(
        count_titled(user_id, title),
        1,
        "exactly one row after the race"
    );
}

/// The dev frontend runs on another origin, so the preflight must allow the header or
/// every create from it would fail.
#[tokio::test]
async fn test_cors_preflight_allows_idempotency_key() {
    let app = axum::Router::new()
        .route("/probe", axum::routing::post(|| async { "ok" }))
        .layer(master_of_coin_backend::middleware::cors::create_cors_layer());
    let server = TestServer::new(app).unwrap();

    let preflight = server
        .method(axum::http::Method::OPTIONS, "/probe")
        .add_header("Origin", "http://localhost:3000")
        .add_header("Access-Control-Request-Method", "POST")
        .add_header("Access-Control-Request-Headers", "idempotency-key")
        .await;
    let allowed = preflight
        .headers()
        .get("access-control-allow-headers")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    assert!(allowed.contains("idempotency-key"), "allowed: {allowed}");
}
