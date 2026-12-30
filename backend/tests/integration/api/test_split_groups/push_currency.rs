//! A push puts the expense in the account's currency (#343).
//!
//! The drift report calls an expense in another currency drifted, so its Push has to be
//! able to fix that. The last test talks to the real SplitPro provider, whose edit replaces
//! the whole expense and used to send the expense's old currency back.

use super::drift::{BOTH, add_split, check, counts, fixture};
use super::*;
use axum::{Json, Router, extract::State, routing::get, routing::post};
use master_of_coin_backend::services::split_provider::{SplitProProvider, UpdateExternalExpense};
use serde_json::Value;
use std::sync::Mutex;

/// Put the only expense in dollars behind MOC's back.
fn to_dollars(fx: &GroupFixture) {
    let mut expense = fx.stub.expenses().remove(0);
    fx.stub.take_expense(&expense.external_expense_id);
    expense.currency_code = "USD".to_string();
    fx.stub.seed_expense(expense);
}

#[tokio::test]
async fn test_a_push_fixes_an_expense_in_another_currency() {
    for provider in BOTH {
        let fx = fixture(provider);
        let id = add_split(&fx, "-100.00", "50.00");
        fx.service.sync_transaction(id).await.unwrap();
        to_dollars(&fx);
        assert_eq!(counts(&check(&fx).await), [0, 1, 0, 0]);

        let items = vec![bulk_push(id)];
        let report = execute_bulk_sync(&fx.service, &fx.pool, fx.user_id, items).await;

        assert_eq!(report.summary.succeeded, 1, "{:?}", report.items);
        assert_eq!(fx.stub.expenses()[0].currency_code, "EUR");
        assert_eq!(fx.stub.created_count(), 1, "updated, not created again");
        assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0], "{provider:?}");
    }
}

type Edits = Arc<Mutex<Vec<Value>>>;

/// A SplitPro holding one 100.00 USD expense. Returns its base URL and the edits it got.
async fn splitpro_with_a_dollar_expense() -> (String, Edits) {
    let expense = json!({
        "id": "sp-1", "name": "Dinner", "amount": "10000", "currency": "USD", "paidBy": 1,
        "expenseDate": "2026-12-01T12:00:00.000Z",
        "expenseParticipants": [
            { "userId": 1, "amount": "5000" },
            { "userId": 2, "amount": "-5000" },
        ],
    });
    let details = json!({ "result": { "data": { "json": expense } } });
    let edits = Edits::default();
    let app = Router::new()
        .route(
            "/api/trpc/expense.getExpenseDetails",
            get(move || async move { Json(details) }),
        )
        .route(
            "/api/trpc/expense.addOrEditExpense",
            post(
                |State(edits): State<Edits>, Json(body): Json<Value>| async move {
                    edits.lock().unwrap().push(body["json"].clone());
                    Json(json!({ "result": { "data": { "json": [{ "id": "sp-1" }] } } }))
                },
            ),
        )
        .with_state(edits.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base_url, edits)
}

#[tokio::test]
async fn test_splitpro_is_sent_the_new_currency_or_else_its_own() {
    let (base_url, edits) = splitpro_with_a_dollar_expense().await;
    let provider = SplitProProvider::new(reqwest::Client::new());
    let credentials = json!({
        "base_url": base_url,
        "session_token": "stub-token",
        "splitpro_user_id": 1,
    });

    for currency_code in [Some("EUR".to_string()), None] {
        let update = UpdateExternalExpense {
            description: None,
            cost: None,
            currency_code,
            date: None,
            group_id: None,
            remove_from_group: false,
            users: None,
            notes: None,
        };
        provider
            .update_expense(&credentials, "sp-1", update)
            .await
            .unwrap();
    }

    let edits = edits.lock().unwrap();
    let sent: Vec<_> = edits
        .iter()
        .map(|e| (&e["currency"], &e["amount"]))
        .collect();
    assert_eq!(
        sent,
        [
            (&json!("EUR"), &json!("10000")),
            (&json!("USD"), &json!("10000"))
        ]
    );
}
