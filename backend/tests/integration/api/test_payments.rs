//! Payments between the user and other people (#364).
//!
//! A payment is a transaction whose splits add up to all of it. It moves the balances like
//! any split, and counts as neither income nor spending.

use super::test_bank_links::Bank;
use super::v2_helpers::*;
use crate::common::*;
use axum_test::{TestResponse, TestServer};
use chrono::{Datelike, Utc};
use diesel::prelude::*;
use master_of_coin_backend::schema::{categories, payments, transactions};
use serde_json::{Value, json};
use uuid::Uuid;

struct Scene {
    server: TestServer,
    user: TestUser,
    account: String,
    pounds: String,
    category: String,
    arya: Uuid,
    bran: Uuid,
}

impl Scene {
    /// Arya owes 20.00 and Bran 40.00 of a dinner, and Arya 15.00 in pounds.
    async fn new(label: &str) -> Self {
        let server = create_test_server().await;
        let user = new_user(&server, label).await;
        let token = user.token();
        let account = create_account(&server, token, "Current", "CHECKING", "EUR").await;
        let pounds = create_account(&server, token, "Pounds", "CHECKING", "GBP").await;
        let category = create_category(&server, token, "Eating out").await;
        let arya = create_test_person(&server, token, "Arya").await.id;
        let bran = create_test_person(&server, token, "Bran").await.id;
        let scene = Self {
            account: str_of(&account, "id").to_string(),
            pounds: str_of(&pounds, "id").to_string(),
            category: str_of(&category, "id").to_string(),
            arya,
            bran,
            server,
            user,
        };
        scene
            .create(json!({ "amount": "-90.00", "splits": shares(&[(arya, "20"), (bran, "40")]) }))
            .await;
        scene
            .create(json!({
                "account_id": scene.pounds, "amount": "-30.00", "splits": shares(&[(arya, "15")]),
            }))
            .await;
        scene
    }

    async fn post(&self, mut body: Value) -> TestResponse {
        for (key, value) in [
            ("account_id", json!(self.account)),
            ("title", json!("Payment")),
            ("date", json!(Utc::now())),
        ] {
            if body.get(key).is_none() {
                body[key] = value;
            }
        }
        post_authenticated(
            &self.server,
            "/api/v1/transactions",
            self.user.token(),
            &body,
        )
        .await
    }

    async fn create(&self, body: Value) -> Value {
        let response = self.post(body).await;
        assert_status(&response, 201);
        extract_json(response)
    }

    async fn put(&self, tx: &Value, body: Value) -> TestResponse {
        let path = format!("/api/v1/transactions/{}", str_of(tx, "id"));
        put_authenticated(&self.server, &path, self.user.token(), &body).await
    }

    async fn edit(&self, tx: &Value, body: Value) -> Value {
        let response = self.put(tx, body).await;
        assert_status(&response, 200);
        extract_json(response)
    }

    async fn get(&self, path: &str) -> Value {
        let path = format!("/api/v1/{path}");
        let response = get_authenticated(&self.server, &path, self.user.token()).await;
        assert_status(&response, 200);
        extract_json(response)
    }

    async fn stored(&self, tx: &Value) -> Value {
        self.get(&format!("transactions/{}", str_of(tx, "id")))
            .await
    }

    async fn delete(&self, path: &str) -> TestResponse {
        let path = format!("/api/v1/{path}");
        delete_authenticated(&self.server, &path, self.user.token()).await
    }

    /// What the person owes the user in one currency; negative when the user owes them.
    async fn net(&self, person: Uuid, currency: &str) -> String {
        let person = self.get(&format!("people/{person}")).await;
        person["debts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|debt| debt["currency"] == currency)
            .map_or("none".to_string(), |debt| str_of(debt, "net").to_string())
    }

    /// Arya in euro, Bran in euro, Arya in pounds.
    async fn nets(&self) -> [String; 3] {
        [
            self.net(self.arya, "EUR").await,
            self.net(self.bran, "EUR").await,
            self.net(self.arya, "GBP").await,
        ]
    }

    async fn balance(&self, account: &str) -> String {
        let account = self.get(&format!("accounts/{account}")).await;
        format!("{:.2}", account["balance"].as_f64().unwrap())
    }

    /// Everything a report or a budget says about this month's euro.
    async fn reports(&self) -> Value {
        let token = self.user.token();
        let mut budgets = Vec::new();
        for filters in [
            json!({}),
            json!({ "category_ids": [self.category] }),
            json!({ "account_ids": [self.account] }),
        ] {
            let budget = create_budget(&self.server, token, "Budget", filters).await;
            let id = str_of(&budget, "id");
            let first = Utc::now().date_naive().with_day(1).unwrap().to_string();
            let range = add_range(&self.server, token, id, 500.0, "MONTHLY", &first, None).await;
            assert_status(&range, 201);
            let budget = self.get(&format!("budgets/{id}")).await;
            budgets.push(budget["current_spending"].clone());
        }
        json!({
            "budgets": budgets,
            "months": self.get("analytics/monthly?months=1").await,
            "categories": self.get("analytics/category-breakdown").await["categories"],
            "trend": self.get("analytics/spending-trend?days=7").await,
        })
    }

    async fn everything(&self) -> Value {
        self.get("transactions").await
    }
}

fn shares(list: &[(Uuid, &str)]) -> Value {
    list.iter()
        .map(|(person_id, amount)| json!({ "person_id": person_id, "amount": amount }))
        .collect()
}

fn from(person: Uuid) -> Value {
    json!({ "person_id": person })
}

fn error(response: TestResponse) -> String {
    let body: Value = extract_json(response);
    body.to_string()
}

#[tokio::test]
async fn test_a_payment_settles_the_senders_own_balance_in_its_currency() {
    let s = Scene::new("pay1").await;
    let before = s.balance(&s.account).await;
    assert_eq!(s.nets().await, ["20.00", "40.00", "15.00"]);

    let tx = s
        .create(json!({
            "amount": "20.00", "splits": shares(&[(s.arya, "20.00")]), "payment": from(s.arya),
        }))
        .await;

    assert_eq!(tx["payment"], from(s.arya));
    assert_eq!(s.stored(&tx).await["payment"], from(s.arya));
    assert_eq!(s.everything().await[0]["payment"], from(s.arya));
    assert_eq!(s.nets().await, ["0.00", "40.00", "15.00"]);
    assert_eq!(before, "-90.00");
    assert_eq!(s.balance(&s.account).await, "-70.00");

    s.create(json!({
        "account_id": s.pounds, "amount": "25.00", "splits": shares(&[(s.arya, "25")]),
        "payment": from(s.arya),
    }))
    .await;
    assert_eq!(s.nets().await, ["0.00", "40.00", "-10.00"]);
}

#[tokio::test]
async fn test_the_sender_and_the_people_it_settles_can_differ() {
    let s = Scene::new("pay2").await;

    // Arya sends 60.00: her own 20.00 and Bran's 40.00.
    s.create(json!({
        "amount": "60.00", "splits": shares(&[(s.arya, "20"), (s.bran, "40")]),
        "payment": from(s.arya),
    }))
    .await;
    assert_eq!(s.nets().await, ["0.00", "0.00", "15.00"]);

    // Arya sends 5.00 for Bran only, then the user sends Bran's 12.50 to Arya.
    let settles_bran = shares(&[(s.bran, "5")]);
    s.create(json!({ "amount": "5.00", "splits": settles_bran, "payment": from(s.arya) }))
        .await;
    assert_eq!(s.nets().await, ["0.00", "-5.00", "15.00"]);
    let settles_bran = shares(&[(s.bran, "12.50")]);
    s.create(json!({ "amount": "-12.50", "splits": settles_bran, "payment": from(s.arya) }))
        .await;
    assert_eq!(s.nets().await, ["0.00", "7.50", "15.00"]);
}

#[tokio::test]
async fn test_amounts_that_do_not_add_up_are_refused() {
    let s = Scene::new("pay3").await;
    let before = (s.everything().await, s.nets().await);
    for list in [
        vec![(s.arya, "20.00"), (s.bran, "39.99")],
        vec![(s.arya, "20.00"), (s.bran, "40.01")],
        vec![(s.arya, "20.00")],
        vec![],
    ] {
        let body = json!({ "amount": "60", "splits": shares(&list), "payment": from(s.arya) });
        assert_status(&s.post(body).await, 422);
    }
    let body = json!({ "amount": "60.00", "payment": from(s.arya) });
    let refused = error(s.post(body).await);
    assert!(refused.contains("Say whose balance"), "{refused}");
    assert_eq!((s.everything().await, s.nets().await), before);

    let tx = s
        .create(json!({
            "amount": "60.00", "splits": shares(&[(s.arya, "20"), (s.bran, "40")]),
            "payment": from(s.arya),
        }))
        .await;
    let before = (s.everything().await, s.nets().await);
    for edit in [
        json!({ "amount": "70.00" }),
        json!({ "amount": "-60.00" }),
        json!({ "splits": shares(&[(s.arya, "20")]) }),
        json!({ "splits": [] }),
        json!({ "amount": "50.00", "payment": from(s.bran) }),
    ] {
        assert_status(&s.put(&tx, edit.clone()).await, 422);
        assert_eq!(
            (s.everything().await, s.nets().await),
            before,
            "{edit} must change nothing"
        );
    }
    let refused = error(s.put(&tx, json!({ "amount": "70.00" })).await);
    assert!(
        refused.contains("The payment is 70.00, but 60.00 of it is assigned"),
        "{refused}"
    );
}

#[tokio::test]
async fn test_what_can_not_be_a_payment_is_refused_on_both_paths() {
    let s = Scene::new("pay4").await;
    let other = new_user(&s.server, "pay4b").await;
    let stranger = create_test_person(&s.server, other.token(), "Stranger")
        .await
        .id;
    let all = shares(&[(s.arya, "10")]);

    let body = json!({ "amount": "10", "splits": all, "payment": from(stranger) });
    assert_status(&s.post(body).await, 401);
    let parts = json!([
        { "category_id": s.category, "amount": "-6" }, { "category_id": null, "amount": "-4" },
    ]);
    let body = json!({ "amount": "-10", "splits": all, "payment": from(s.arya), "parts": parts });
    let refused = error(s.post(body).await);
    assert!(refused.contains("divided between categories"), "{refused}");

    let divided = s.create(json!({ "amount": "-10", "parts": parts })).await;
    let edit = json!({ "splits": all, "payment": from(s.arya) });
    let refused = error(s.put(&divided, edit.clone()).await);
    assert!(refused.contains("divided between categories"), "{refused}");

    let payment = s
        .create(json!({ "amount": "-10", "splits": all, "payment": from(s.arya) }))
        .await;
    assert_status(&s.put(&payment, json!({ "parts": parts })).await, 422);
    assert_status(
        &s.put(&payment, json!({ "payment": from(stranger) })).await,
        401,
    );
    assert_eq!(s.stored(&payment).await["payment"], from(s.arya));

    // A bill Arya paid is on a debt account.
    let bill = post_authenticated(
        &s.server,
        "/api/v1/debt-transactions",
        s.user.token(),
        &json!({
            "payer_person_id": s.arya, "currency": "EUR", "title": "Taxi", "amount": 10.0,
            "date": Utc::now(),
        }),
    )
    .await;
    assert_status(&bill, 201);
    let bill: Value = extract_json(bill);
    let refused = error(s.put(&bill, json!({ "payment": from(s.arya) })).await);
    assert!(refused.contains("an account of your own"), "{refused}");

    let transfer = post_authenticated(
        &s.server,
        "/api/v1/transfers",
        s.user.token(),
        &json!({
            "from_account_id": s.account,
            "to_account_id": str_of(
                &create_account(&s.server, s.user.token(), "Savings", "SAVINGS", "EUR").await, "id"),
            "from_amount": 10.0, "date": Utc::now(), "title": "Save",
        }),
    )
    .await;
    assert_status(&transfer, 201);
    let leg = extract_json::<Value>(transfer)["from_transaction"].clone();
    let refused = error(s.put(&leg, edit).await);
    assert!(refused.contains("transfer"), "{refused}");
}

#[tokio::test]
async fn test_payments_are_neither_income_nor_spending() {
    let s = Scene::new("pay5").await;
    s.create(json!({ "amount": "-12.00", "category_id": s.category }))
        .await;
    s.create(json!({ "amount": "100.00" })).await;
    let before = s.reports().await;

    let mut made = Vec::new();
    for amount in ["33.00", "-33.00"] {
        for category in [json!(null), json!(s.category)] {
            made.push(
                s.create(json!({
                    "amount": amount, "category_id": category,
                    "splits": shares(&[(s.arya, "33")]), "payment": from(s.arya),
                }))
                .await,
            );
        }
    }
    assert_eq!(s.reports().await, before);

    // The money in counts as income again once it is an ordinary transaction.
    let undone = s.edit(&made[0], json!({ "payment": null })).await;
    assert_eq!(undone["payment"], json!(null));
    let months = s.get("analytics/monthly?months=1").await;
    assert_eq!(str_of(&months[0], "income"), "133.00");
    s.edit(&made[0], json!({ "payment": from(s.arya) })).await;
    assert_eq!(s.reports().await, before);
}

#[tokio::test]
async fn test_an_existing_transaction_is_marked_without_adding_one() {
    let s = Scene::new("pay6").await;
    let tx = s
        .create(json!({
            "amount": "40.00", "title": "BRAN S TRANSFER", "category_id": s.category,
        }))
        .await;
    let balance = s.balance(&s.account).await;
    let count = s.everything().await.as_array().unwrap().len();
    assert_eq!(tx["payment"], json!(null));

    let marked = s
        .edit(
            &tx,
            json!({ "splits": shares(&[(s.bran, "40")]), "payment": from(s.bran) }),
        )
        .await;

    assert_eq!(marked["payment"], from(s.bran));
    for key in ["id", "title", "amount", "date", "account_id", "category_id"] {
        assert_eq!(marked[key], tx[key], "{key}");
    }
    assert_eq!(s.everything().await.as_array().unwrap().len(), count);
    assert_eq!(s.balance(&s.account).await, balance);
    assert_eq!(s.nets().await, ["20.00", "0.00", "15.00"]);

    // An edit that says nothing about it leaves it a payment.
    let renamed = s.edit(&tx, json!({ "title": "From Bran" })).await;
    assert_eq!(renamed["payment"], from(s.bran));
    let undone = s.edit(&tx, json!({ "payment": null, "splits": [] })).await;
    assert_eq!(undone["payment"], json!(null));
    assert_eq!(undone["category_id"], tx["category_id"]);
    assert_eq!(s.nets().await, ["20.00", "40.00", "15.00"]);
}

#[tokio::test]
async fn test_editing_deleting_and_restoring_a_payment_moves_the_balances() {
    let s = Scene::new("pay7").await;
    let sansa = create_test_person(&s.server, s.user.token(), "Sansa")
        .await
        .id;
    let tx = s
        .create(json!({
            "amount": "20.00", "splits": shares(&[(s.arya, "20")]), "payment": from(sansa),
        }))
        .await;
    assert_eq!(s.nets().await, ["0.00", "40.00", "15.00"]);

    // It is now 30.00 from the user to Arya, for Bran.
    let edit = json!({
        "amount": "-30.00", "splits": shares(&[(s.bran, "30")]), "payment": from(s.arya),
    });
    s.edit(&tx, edit).await;
    assert_eq!(s.nets().await, ["20.00", "70.00", "15.00"]);
    s.edit(&tx, json!({ "payment": from(sansa) })).await;

    let path = format!("transactions/{}", str_of(&tx, "id"));
    assert_success(&s.delete(&path).await);
    assert_eq!(s.nets().await, ["20.00", "40.00", "15.00"]);
    let trash = s.get("transactions?is_deleted=true").await;
    assert_eq!(trash[0]["payment"], from(sansa));
    let restore = post_authenticated(
        &s.server,
        &format!("/api/v1/{path}/restore"),
        s.user.token(),
        &json!({}),
    )
    .await;
    assert_status(&restore, 200);
    assert_eq!(
        extract_json::<Value>(restore)["payment"],
        from(sansa),
        "a restored payment is one"
    );
    assert_eq!(s.nets().await, ["20.00", "70.00", "15.00"]);

    // Somebody recorded as the sender can't disappear from under it.
    let person = format!("people/{sansa}");
    assert_error(&s.delete(&person).await);
    assert_success(&s.delete(&path).await);
    assert_success(&s.delete(&format!("{path}?is_permanent=true")).await);
    assert_success(&s.delete(&person).await);
}

#[tokio::test]
async fn test_a_payment_is_never_uncategorised() {
    let s = Scene::new("pay8").await;
    let all = shares(&[(s.arya, "10")]);
    let payment = s
        .create(json!({ "amount": "10", "splits": all, "payment": from(s.arya) }))
        .await;
    let listed = s.get("transactions?category_id=uncategorised").await;
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 2, "the two bills");
    assert!(listed.iter().all(|tx| tx["id"] != payment["id"]));
}

#[tokio::test]
async fn test_imported_money_that_belongs_to_others_in_full_is_a_payment() {
    let b = Bank::new("pay9").await;
    let arya = create_test_person(&b.server, &b.token, "Arya").await.id;
    let bran = create_test_person(&b.server, &b.token, "Bran").await.id;
    let row = |title: &str, amount: &str, splits: Value| {
        json!({
            "account_id": Uuid::nil(), "title": title, "amount": amount,
            "date": "2026-12-01T12:00:00Z", "splits": splits,
        })
    };
    let mut named = row("named", "-9.00", shares(&[(arya, "9")]));
    named["payment"] = from(bran);
    let rows = json!([
        row("full", "30.00", shares(&[(arya, "10"), (bran, "20")])),
        row("part", "30.00", shares(&[(arya, "10")])),
        row("bought", "-30.00", shares(&[(arya, "30")])),
        row("alone", "30.00", json!([])),
        named,
    ]);
    for bank in [false, true] {
        let mut body = json!({ "account_id": b.account.id, "transactions": rows });
        if bank {
            body["bank_sync_metadata"] = json!({
                "bank_provider_id": b.provider_id,
                "external_transaction_ids": ["1", "2", "3", "4", "5"],
            });
        }
        let response = post_authenticated(
            &b.server,
            "/api/v1/transactions/bulk-create",
            &b.token,
            &body,
        )
        .await;
        assert_status(&response, 200);
        let data = extract_json::<Value>(response)["data"].clone();
        let found: Vec<_> = data["transactions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tx| (str_of(tx, "title"), tx["payment"].clone()))
            .collect();
        let expected = vec![
            ("full", json!({ "person_id": null })),
            ("part", json!(null)),
            ("bought", json!(null)),
            ("alone", json!(null)),
            ("named", from(bran)),
        ];
        assert_eq!(found, expected, "bank: {bank}");
    }
}

/// The statement of the migration, for this user's rows only.
fn migrate(conn: &mut PgConnection, user_id: Uuid) -> usize {
    let sql = include_str!("../../../migrations/2026-12-31-200000-0000_create_payments/up.sql");
    let insert = &sql[sql.find("INSERT INTO payments").unwrap()..];
    let insert = insert.trim_end().trim_end_matches(';');
    diesel::sql_query(format!("{insert} AND t.user_id = '{user_id}'"))
        .execute(conn)
        .unwrap()
}

#[tokio::test]
async fn test_the_upgrade_turns_only_certain_repayments_into_payments() {
    let s = Scene::new("pay10").await;
    let excluded = Uuid::parse_str(&s.category).unwrap();
    diesel::update(categories::table.find(excluded))
        .set(categories::is_excluded_from_analysis.eq(true))
        .execute(&mut get_test_db_pool().get().unwrap())
        .unwrap();
    let both = shares(&[(s.arya, "10"), (s.bran, "20")]);
    let make = |title: &'static str, amount: &'static str, splits: Value| {
        s.create(json!({
            "title": title, "amount": amount, "splits": splits, "category_id": s.category,
        }))
    };
    let full = make("full", "30.00", both.clone()).await;
    let trashed = make("trashed", "30.00", both.clone()).await;
    make("part", "30.01", both.clone()).await;
    make("bought", "-30.00", both).await;
    make("alone", "30.00", json!([])).await;
    let path = format!("transactions/{}", str_of(&trashed, "id"));
    assert_success(&s.delete(&path).await);

    let figures = async || {
        let mut rows = s.everything().await;
        for row in rows.as_array_mut().unwrap() {
            row["payment"] = json!(null);
        }
        let balances = (s.balance(&s.account).await, s.nets().await);
        (rows, balances, s.reports().await)
    };
    let before = figures().await;
    let mut conn = get_test_db_pool().get().unwrap();

    assert_eq!(migrate(&mut conn, s.user.id()), 2);

    let found: Vec<(Uuid, Option<Uuid>)> = payments::table
        .inner_join(transactions::table)
        .filter(transactions::user_id.eq(s.user.id()))
        .select((payments::transaction_id, payments::person_id))
        .load(&mut conn)
        .unwrap();
    let mut found: Vec<String> = found
        .into_iter()
        .map(|(id, person)| {
            assert_eq!(person, None, "nobody recorded who sent it");
            id.to_string()
        })
        .collect();
    let mut expected = vec![
        str_of(&full, "id").to_string(),
        str_of(&trashed, "id").to_string(),
    ];
    found.sort();
    expected.sort();
    assert_eq!(found, expected);
    assert_eq!(figures().await, before);
    assert_eq!(s.stored(&full).await["payment"], from_nobody());
}

fn from_nobody() -> Value {
    json!({ "person_id": null })
}
