//! The `date` Splitwise receives must carry its UTC designator (#100).
//!
//! A naive `YYYY-MM-DDTHH:MM:SS` is read by Splitwise in the account's own timezone,
//! so an IST account filed every expense 5h30m early and anything stamped before
//! 05:30 UTC landed on the previous day. These tests point the provider at a local
//! capture server and assert the exact form value sent on create and on update.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::{Form, Json, Router, extract::State, http::Uri};
use chrono::{DateTime, TimeZone, Utc};
use master_of_coin_backend::services::split_provider::{
    CreateExternalExpense, ExpenseUser, SplitProvider, SplitwiseProvider, UpdateExternalExpense,
};
use serde_json::{Value, json};

/// Every request the fake Splitwise received: path plus decoded form body.
type Captured = Arc<Mutex<Vec<(String, HashMap<String, String>)>>>;

async fn capture(
    State(captured): State<Captured>,
    uri: Uri,
    Form(form): Form<HashMap<String, String>>,
) -> Json<Value> {
    captured
        .lock()
        .unwrap()
        .push((uri.path().to_string(), form));
    Json(json!({ "expenses": [{ "id": 4790879355_i64 }], "errors": {} }))
}

/// Start a fake Splitwise API on a random local port; returns its base URL.
async fn start_fake_splitwise() -> (String, Captured) {
    let captured: Captured = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new().fallback(capture).with_state(captured.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake splitwise");
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), captured)
}

fn credentials() -> Value {
    json!({ "access_token": "test-token" })
}

fn users() -> Vec<ExpenseUser> {
    vec![
        ExpenseUser {
            external_user_id: "1".to_string(),
            paid_share: "10.00".to_string(),
            owed_share: "5.00".to_string(),
        },
        ExpenseUser {
            external_user_id: "2".to_string(),
            paid_share: "0.00".to_string(),
            owed_share: "5.00".to_string(),
        },
    ]
}

/// Before 05:30 UTC: the class that crossed midnight backwards under IST.
fn early_morning_utc() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, 5, 2, 34, 0).unwrap()
}

/// The sent value must be an explicit UTC instant that round-trips exactly.
fn assert_utc_date(sent: &str, expected: DateTime<Utc>) {
    assert_eq!(
        sent, "2026-10-05T02:34:00Z",
        "date must carry the Z designator"
    );
    let parsed = DateTime::parse_from_rfc3339(sent)
        .unwrap_or_else(|e| panic!("date {sent:?} is not RFC 3339 with an offset: {e}"))
        .with_timezone(&Utc);
    assert_eq!(parsed, expected, "same instant");
    assert_eq!(
        parsed.date_naive(),
        expected.date_naive(),
        "same calendar day"
    );
}

#[tokio::test]
async fn test_create_expense_sends_utc_date() {
    let (base_url, captured) = start_fake_splitwise().await;
    let provider = SplitwiseProvider::with_base_url(base_url);

    provider
        .create_expense(
            &credentials(),
            CreateExternalExpense {
                description: "T212 BM57U9HC".to_string(),
                cost: "10.00".to_string(),
                currency_code: "EUR".to_string(),
                date: early_morning_utc(),
                group_id: None,
                users: users(),
                notes: None,
            },
        )
        .await
        .expect("create_expense against fake splitwise");

    let requests = captured.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    let (path, form) = &requests[0];
    assert_eq!(path, "/create_expense");
    assert_utc_date(&form["date"], early_morning_utc());
}

#[tokio::test]
async fn test_update_expense_sends_utc_date() {
    let (base_url, captured) = start_fake_splitwise().await;
    let provider = SplitwiseProvider::with_base_url(base_url);

    provider
        .update_expense(
            &credentials(),
            "4790879355",
            UpdateExternalExpense {
                description: None,
                cost: None,
                currency_code: None,
                date: Some(early_morning_utc()),
                group_id: None,
                remove_from_group: false,
                users: None,
                notes: None,
            },
        )
        .await
        .expect("update_expense against fake splitwise");

    let requests = captured.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    let (path, form) = &requests[0];
    assert_eq!(path, "/update_expense/4790879355");
    assert_utc_date(&form["date"], early_morning_utc());
}

fn update_request(group_id: Option<i64>, remove_from_group: bool) -> UpdateExternalExpense {
    UpdateExternalExpense {
        description: None,
        cost: None,
        currency_code: None,
        date: None,
        group_id,
        remove_from_group,
        users: None,
        notes: None,
    }
}

/// A push puts the expense in the account's currency (#343).
#[tokio::test]
async fn test_update_expense_sends_the_currency_when_there_is_one() {
    let (base_url, captured) = start_fake_splitwise().await;
    let provider = SplitwiseProvider::with_base_url(base_url);

    for currency_code in [Some("EUR".to_string()), None] {
        let request = UpdateExternalExpense {
            currency_code,
            ..update_request(None, false)
        };
        provider
            .update_expense(&credentials(), "4790879355", request)
            .await
            .expect("update_expense against fake splitwise");
    }

    let requests = captured.lock().unwrap().clone();
    let sent = |i: usize| requests[i].1.get("currency_code").map(String::as_str);
    assert_eq!([sent(0), sent(1)], [Some("EUR"), None]);
}

/// Leaving a group MOC put the expense in sends `group_id=0`, Splitwise's
/// "non-group expenses" (#111).
#[tokio::test]
async fn test_update_expense_leaving_a_group_sends_group_id_zero() {
    let (base_url, captured) = start_fake_splitwise().await;
    let provider = SplitwiseProvider::with_base_url(base_url);

    provider
        .update_expense(&credentials(), "4790879355", update_request(None, true))
        .await
        .expect("update_expense against fake splitwise");

    let requests = captured.lock().unwrap().clone();
    assert_eq!(requests[0].1.get("group_id").map(String::as_str), Some("0"));
}

/// An ungrouped edit omits `group_id`, leaving any hand-made grouping alone, and a
/// grouped edit sends its group.
#[tokio::test]
async fn test_update_expense_group_id_is_omitted_or_kept() {
    let (base_url, captured) = start_fake_splitwise().await;
    let provider = SplitwiseProvider::with_base_url(base_url);

    provider
        .update_expense(&credentials(), "4790879355", update_request(None, false))
        .await
        .expect("ungrouped update");
    provider
        .update_expense(
            &credentials(),
            "4790879355",
            update_request(Some(42), false),
        )
        .await
        .expect("grouped update");

    let requests = captured.lock().unwrap().clone();
    assert_eq!(requests[0].1.get("group_id"), None);
    assert_eq!(
        requests[1].1.get("group_id").map(String::as_str),
        Some("42")
    );
}
