//! Debts stay per currency, and a repayment is an ordinary transaction with a split (#347).
//!
//! "Settle up" is gone. What replaces it is what people already did: record the bank payment
//! with a split, or a payment with no bank behind it as "someone else paid".

use super::v2_helpers::*;
use crate::common::*;
use bigdecimal::BigDecimal;
use diesel::prelude::*;
use master_of_coin_backend::{
    models::{NewTransaction, NewTransactionSplit},
    repositories::transaction::{create_split_conn, create_transaction_conn},
};
use serde_json::{Value, json};
use std::str::FromStr;
use uuid::Uuid;

const DATE: &str = "2026-12-01T12:00:00Z";

/// A user with a euro and a rupee account and one friend.
struct Scene {
    server: axum_test::TestServer,
    user: TestUser,
    eur: Uuid,
    inr: Uuid,
    friend: Uuid,
}

impl Scene {
    async fn new(label: &str) -> Self {
        let server = create_test_server().await;
        let user = new_user(&server, label).await;
        let eur = account(&server, &user, "Euro", "EUR").await;
        let inr = account(&server, &user, "Rupee", "INR").await;
        let friend = create_test_person(&server, user.token(), "Robin").await.id;
        Self {
            server,
            user,
            eur,
            inr,
            friend,
        }
    }

    async fn get(&self, path: &str) -> Value {
        let response = get_authenticated(&self.server, path, self.user.token()).await;
        assert_status(&response, 200);
        extract_json(response)
    }

    /// Record a transaction shared with the friend, as the form does.
    async fn shared(&self, account: Uuid, amount: f64, share: f64) -> String {
        let body = json!({
            "account_id": account,
            "title": "Shared",
            "amount": amount,
            "date": DATE,
            "splits": [{"person_id": self.friend, "amount": share}],
        });
        let response = post_authenticated(
            &self.server,
            "/api/v1/transactions",
            self.user.token(),
            &body,
        )
        .await;
        assert_status(&response, 201);
        extract_json::<Value>(response)["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// The friend paid (or was paid): no account of the user's moves.
    async fn by_friend(&self, currency: &str, amount: f64) {
        let body = json!({
            "payer_person_id": self.friend,
            "currency": currency,
            "title": "Written off",
            "amount": amount,
            "date": DATE,
        });
        let response = post_authenticated(
            &self.server,
            "/api/v1/debt-transactions",
            self.user.token(),
            &body,
        )
        .await;
        assert_status(&response, 201);
        // Its account is hidden, so the row itself has to say what it is in.
        let row: Value = extract_json(response);
        let path = format!("/api/v1/transactions/{}", row["id"].as_str().unwrap());
        let read = self.get(&path).await;
        for row in [row, read] {
            assert_eq!(row["debt_metadata"]["currency"], currency);
        }
    }

    /// `[currency, net]` for each currency. All three endpoints must agree.
    async fn nets(&self) -> Vec<(String, String)> {
        let one = self.get(&format!("/api/v1/people/{}", self.friend)).await;
        let debts = self
            .get(&format!("/api/v1/people/{}/debts", self.friend))
            .await;
        let list = self.get("/api/v1/people").await;
        assert_eq!(one["debts"], debts["debts"]);
        assert_eq!(one["debts"], list[0]["debts"]);
        assert_eq!(one["transaction_count"], list[0]["transaction_count"]);
        debts["debts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                let text = |key: &str| d[key].as_str().unwrap().to_string();
                (text("currency"), text("net"))
            })
            .collect()
    }

    async fn balance(&self, account: Uuid) -> Value {
        let row = self.get(&format!("/api/v1/accounts/{account}")).await;
        assert!(!row["balance"].is_null(), "{row}");
        row["balance"].clone()
    }
}

async fn account(
    server: &axum_test::TestServer,
    user: &TestUser,
    name: &str,
    currency: &str,
) -> Uuid {
    let body = json!({"name": name, "account_type": "CHECKING", "currency": currency});
    let response = post_authenticated(server, "/api/v1/accounts", user.token(), &body).await;
    assert_status(&response, 201);
    let row: Value = extract_json(response);
    row["id"].as_str().unwrap().parse().unwrap()
}

fn nets(rows: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut rows: Vec<_> = rows
        .iter()
        .map(|(currency, net)| (currency.to_string(), net.to_string()))
        .collect();
    rows.sort();
    rows
}

fn sorted(mut rows: Vec<(String, String)>) -> Vec<(String, String)> {
    rows.sort();
    rows
}

#[tokio::test]
async fn the_settle_endpoint_is_gone() {
    let s = Scene::new("settlegone").await;
    s.shared(s.eur, -40.0, 20.0).await;
    let before = s.balance(s.eur).await;

    let response = post_authenticated(
        &s.server,
        &format!("/api/v1/people/{}/settle", s.friend),
        s.user.token(),
        &json!({"amount": 20.0, "account_id": s.eur}),
    )
    .await;

    assert_status(&response, 404);
    assert_eq!(s.nets().await, nets(&[("EUR", "20.00")]));
    assert_eq!(s.balance(s.eur).await, before);
}

/// The issue's example: 900 EUR owed to the user, 20,000 INR owed by them. Added raw that
/// is -19,100, which made Settle record the friend's payment as the user's.
#[tokio::test]
async fn a_repayment_reduces_the_debt_in_its_own_currency() {
    let s = Scene::new("repay").await;
    s.shared(s.eur, -1800.0, 900.0).await;
    s.by_friend("INR", -20000.0).await;
    assert_eq!(
        sorted(s.nets().await),
        nets(&[("EUR", "900.00"), ("INR", "-20000.00")])
    );

    // Robin sends 400 EUR: money in, split with Robin.
    s.shared(s.eur, 400.0, 400.0).await;
    assert_eq!(
        sorted(s.nets().await),
        nets(&[("EUR", "500.00"), ("INR", "-20000.00")])
    );

    // The user pays the rupees back: money out, split with Robin.
    s.shared(s.inr, -20000.0, 20000.0).await;
    assert_eq!(
        sorted(s.nets().await),
        nets(&[("EUR", "500.00"), ("INR", "0.00")])
    );
}

#[tokio::test]
async fn each_currency_reports_both_sides() {
    let s = Scene::new("bothsides").await;
    s.shared(s.eur, -100.0, 60.0).await;
    s.by_friend("EUR", -25.5).await;
    s.shared(s.inr, -10.0, 5.0).await;

    let person = s.get(&format!("/api/v1/people/{}", s.friend)).await;
    let eur = person["debts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["currency"] == "EUR")
        .unwrap();
    assert_eq!(
        *eur,
        json!({"currency": "EUR", "owes_me": "60.00", "i_owe": "25.50", "net": "34.50"})
    );
    assert_eq!(person["transaction_count"], 3);
    // The old field added every currency into one number.
    assert!(person.get("debt_summary").is_none());
}

#[tokio::test]
async fn a_debt_can_be_written_off_without_a_bank_payment() {
    let s = Scene::new("writeoff").await;
    s.shared(s.eur, -100.0, 50.0).await;
    let before = s.balance(s.eur).await;

    s.by_friend("EUR", -50.0).await;
    assert_eq!(s.nets().await, nets(&[("EUR", "0.00")]));

    // And the other way: the friend lets the user off.
    s.by_friend("INR", -300.0).await;
    s.by_friend("INR", 300.0).await;
    assert_eq!(
        sorted(s.nets().await),
        nets(&[("EUR", "0.00"), ("INR", "0.00")])
    );
    assert_eq!(s.balance(s.eur).await, before);
}

/// The dashboard totals are in the user's currency: converted, then netted per person.
#[tokio::test]
async fn the_dashboard_converts_debts_before_adding_them() {
    let s = Scene::new("dashdebt").await;
    s.shared(s.eur, -1800.0, 900.0).await;
    s.by_friend("INR", -18000.0).await;

    let dashboard = s.get("/api/v1/dashboard").await;
    assert_eq!(dashboard["currency"], "EUR");
    let total = |key: &str| {
        let text = dashboard["debt_overview"][key].as_str().unwrap();
        BigDecimal::from_str(text)
            .unwrap()
            .with_scale_round(2, bigdecimal::RoundingMode::HalfUp)
    };
    // The test rates have 90 INR to the euro: 900 - 200.
    assert_eq!(total("total_owed_to_me"), BigDecimal::from(700));
    assert_eq!(total("total_i_owe"), BigDecimal::from(0));
}

/// A row exactly as Settle up wrote it: no category, its fixed wording, one split kept off
/// the split provider.
fn old_settlement(s: &Scene) -> Uuid {
    let mut conn = get_test_db_pool().get().unwrap();
    conn.transaction::<_, master_of_coin_backend::errors::ApiError, _>(|conn| {
        let row = create_transaction_conn(
            conn,
            NewTransaction {
                user_id: s.user.id(),
                account_id: s.eur,
                category_id: None,
                title: "Debt settlement with Robin".to_string(),
                amount: BigDecimal::from(20),
                date: DATE.parse().unwrap(),
                notes: Some("Settlement of debt with Robin".to_string()),
                split_group_id: None,
            },
        )?;
        create_split_conn(
            conn,
            NewTransactionSplit {
                transaction_id: row.id,
                person_id: s.friend,
                amount: BigDecimal::from(-20),
                sync_skipped: true,
            },
        )?;
        Ok(row.id)
    })
    .unwrap()
}

#[tokio::test]
async fn an_old_settlement_still_opens_edits_deletes_and_restores() {
    let s = Scene::new("oldsettle").await;
    s.shared(s.eur, -100.0, 50.0).await;
    let id = old_settlement(&s);
    let path = format!("/api/v1/transactions/{id}");
    let token = s.user.token();
    assert_eq!(s.nets().await, nets(&[("EUR", "30.00")]));

    let row = s.get(&path).await;
    assert_eq!(row["amount"], "20.00");
    assert_eq!(row["splits"][0]["amount"], "-20.00");
    assert_eq!(row["splits"][0]["sync_skipped"], true);

    // What the edit form sends.
    let edit = json!({
        "account_id": s.eur,
        "title": "Robin paid me back",
        "amount": 25.0,
        "date": DATE,
        "splits": [{"person_id": s.friend, "amount": 25.0}],
    });
    let response = put_authenticated(&s.server, &path, token, &edit).await;
    assert_status(&response, 200);
    let row = s.get(&path).await;
    assert_eq!(row["title"], "Robin paid me back");
    assert_eq!(row["splits"][0]["sync_skipped"], true);
    assert_eq!(s.nets().await, nets(&[("EUR", "25.00")]));

    let response = delete_authenticated(&s.server, &path, token).await;
    assert_status(&response, 200);
    assert_eq!(s.nets().await, nets(&[("EUR", "50.00")]));

    let response =
        post_authenticated(&s.server, &format!("{path}/restore"), token, &json!({})).await;
    assert_status(&response, 200);
    assert_eq!(s.nets().await, nets(&[("EUR", "25.00")]));
    assert_eq!(s.get(&path).await["splits"][0]["sync_skipped"], true);
}
