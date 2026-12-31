//! People on Splitwise without a last name or an email are still read (#334), and can
//! connect their own account (#351).
//!
//! Splitwise sends `null` for either, and for many real friends it does.

use super::splitpro_replies::CapturedLog;
use super::*;
use axum::{Json, Router, routing::get};
use master_of_coin_backend::{
    handlers::split_providers::read_splitwise_friends,
    services::{
        split_provider::{SplitProvider, SplitwiseProvider},
        splitwise_oauth::read_splitwise_user,
    },
};
use serde_json::Value;
use tracing::Level;

fn read(friends: Value) -> Value {
    json!(read_splitwise_friends(&json!({ "friends": friends })).unwrap())
}

#[test]
fn test_splitwise_friends_without_a_last_name_or_email_are_listed() {
    let (log, _guard) = CapturedLog::start(Level::WARN);

    let friends = read(json!([
        { "id": 1, "first_name": "Arya", "last_name": "Stark", "email": "arya@example.test" },
        { "id": 2, "first_name": "Hodor", "last_name": null, "email": "hodor@example.test" },
        { "id": 3, "first_name": "Jon", "last_name": "Snow", "email": null },
        { "id": 4, "first_name": "Varys " },
        { "id": 5, "first_name": null, "last_name": "Clegane", "email": null },
    ]));

    let friend = |id: i64, first: &str, last: &str, email: &str, full: &str| {
        json!({
            "id": id, "first_name": first, "last_name": last, "email": email, "full_name": full,
        })
    };
    assert_eq!(
        friends,
        json!([
            friend(1, "Arya", "Stark", "arya@example.test", "Arya Stark"),
            friend(2, "Hodor", "", "hodor@example.test", "Hodor"),
            friend(3, "Jon", "Snow", "", "Jon Snow"),
            friend(4, "Varys", "", "", "Varys"),
            friend(5, "", "Clegane", "", "Clegane"),
        ])
    );
    assert_eq!(
        log.text(),
        "",
        "everyone was read, so nothing to warn about"
    );
}

#[test]
fn test_splitwise_friends_that_cannot_be_read_are_counted_in_a_warning() {
    let (log, _guard) = CapturedLog::start(Level::WARN);

    let friends = read(json!([
        { "id": 1, "first_name": "Arya" },
        { "id": null, "first_name": "Nameless", "email": "nobody@example.test" },
        { "first_name": "Faceless" },
    ]));

    assert_eq!(friends.as_array().unwrap().len(), 1);
    let log = log.text();
    assert!(log.contains("Left out 2 of 3 Splitwise friends"), "{log}");
    assert!(
        !log.contains("Nameless") && !log.contains("nobody@"),
        "the log must not hold personal details: {log}"
    );
}

#[test]
fn test_splitwise_user_without_a_name_or_email_can_connect() {
    for user in [
        json!({ "id": 9, "first_name": "Arya", "last_name": "Stark", "email": "arya@example.test" }),
        json!({ "id": 9, "first_name": "Hodor", "last_name": null, "email": "hodor@example.test" }),
        json!({ "id": 9, "first_name": "Jon", "last_name": "Snow", "email": null }),
        json!({ "id": 9, "first_name": null, "last_name": null, "email": null }),
        json!({ "id": 9 }),
    ] {
        let read = read_splitwise_user(&json!({ "user": user }).to_string());
        assert_eq!(
            read.map(|u| u.id).map_err(|e| e.to_string()),
            Ok(9),
            "{user}"
        );
    }
}

/// The id is what the connection is stored under, so an answer without one is refused.
#[test]
fn test_splitwise_answer_without_a_user_id_is_refused() {
    for body in [
        json!({ "user": { "id": null, "first_name": "Nameless" } }),
        json!({ "user": { "first_name": "Faceless" } }),
        json!({ "user": null }),
        json!({}),
    ] {
        assert!(read_splitwise_user(&body.to_string()).is_err(), "{body}");
    }
    assert!(read_splitwise_user("<html>").is_err());
}

/// Group members and the expenses a drift check reads have the same gaps.
#[tokio::test]
async fn test_splitwise_groups_and_expenses_keep_people_without_a_last_name() {
    let person = json!({ "id": 2, "first_name": "Hodor", "last_name": null, "email": null });
    let expense = json!({
        "id": 7, "description": "Dinner", "cost": "10.0", "currency_code": "EUR",
        "date": "2026-10-05T12:00:00Z", "deleted_at": null,
        "users": [{ "user": person, "user_id": 2, "paid_share": "0.0", "owed_share": "10.0" }],
    });
    let groups = json!({ "groups": [{ "id": 5, "name": "Winterfell", "members": [person] }] });
    let expenses = json!({ "expenses": [expense] });
    let one = json!({ "expense": expense });
    let app = Router::new()
        .route("/get_groups", get(async move || Json(groups)))
        .route("/get_expenses", get(async move || Json(expenses)))
        .route("/get_expense/7", get(async move || Json(one)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let splitwise = SplitwiseProvider::with_base_url(base_url);
    let credentials = json!({ "access_token": "fake", "splitwise_user_id": 9 });

    let groups = splitwise.get_groups(&credentials).await.unwrap();
    assert_eq!(groups[0].members.len(), 1);
    assert_eq!(groups[0].members[0].display_name(), "Hodor");

    let listed = splitwise
        .get_expenses(&credentials, None, None, None, None, None)
        .await
        .unwrap()
        .expenses;
    let single = splitwise.get_expense_by_id(&credentials, "7").await;
    for expense in [&listed[0], &single.unwrap().unwrap()] {
        assert_eq!(expense.users.len(), 1);
        let user = &expense.users[0];
        assert_eq!((&*user.first_name, &*user.last_name), ("Hodor", ""));
    }
}
