//! One transaction divided between several categories (#348).

use super::test_bank_links::Bank;
use super::v2_helpers::*;
use crate::common::*;
use axum_test::{TestResponse, TestServer};
use chrono::{Datelike, Utc};
use master_of_coin_backend::models::PersonResponse;
use serde_json::{Value, json};

/// A user with a EUR account, two categories and somebody to split with.
struct Fixture {
    server: TestServer,
    user: TestUser,
    account: String,
    groceries: String,
    grooming: String,
    friend: PersonResponse,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let server = create_test_server().await;
        let user = new_user(&server, label).await;
        let token = user.token();
        let account = create_account(&server, token, "Current", "CHECKING", "EUR").await;
        let groceries = create_category(&server, token, "Groceries").await;
        let grooming = create_category(&server, token, "Grooming").await;
        let friend = create_test_person(&server, token, "Friend").await;
        Self {
            account: str_of(&account, "id").to_string(),
            groceries: str_of(&groceries, "id").to_string(),
            grooming: str_of(&grooming, "id").to_string(),
            friend,
            server,
            user,
        }
    }

    /// The shop in the issue: 35.00 groceries and 15.00 grooming.
    fn shop(&self) -> Value {
        json!([
            {"category_id": self.groceries, "amount": "-35.00"},
            {"category_id": self.grooming, "amount": "-15.00", "note": "Shampoo"},
        ])
    }

    async fn post(&self, mut body: Value) -> TestResponse {
        body["account_id"] = json!(self.account);
        body["title"] = json!("Supermarket");
        body["date"] = json!(Utc::now());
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

    async fn delete(&self, path: &str) {
        let path = format!("/api/v1/{path}");
        assert_success(&delete_authenticated(&self.server, &path, self.user.token()).await);
    }

    /// Current spending of a new monthly budget with these filters.
    async fn budget(&self, filters: Value) -> String {
        let token = self.user.token();
        let budget = create_budget(&self.server, token, "Budget", filters).await;
        let id = str_of(&budget, "id");
        let first = Utc::now().date_naive().with_day(1).unwrap().to_string();
        let range = add_range(&self.server, token, id, 500.0, "MONTHLY", &first, None).await;
        assert_status(&range, 201);
        let budget = self.get(&format!("budgets/{id}")).await;
        format!("{:.2}", dec(&budget, "current_spending"))
    }

    /// This month's spend per category name, from the dashboard and reports endpoint.
    async fn breakdown(&self) -> Vec<(String, String)> {
        let spend = self.get("analytics/category-breakdown").await;
        spend["categories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                let name = c["category_name"].as_str().unwrap_or("none").to_string();
                (name, format!("{:.2}", dec(c, "total")))
            })
            .collect()
    }

    async fn month(&self) -> [String; 2] {
        let months = self.get("analytics/monthly?months=1").await;
        [
            str_of(&months[0], "income").to_string(),
            str_of(&months[0], "spend").to_string(),
        ]
    }
}

fn message(response: TestResponse) -> String {
    let body: Value = extract_json(response);
    body.to_string()
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

/// `(category, amount, note)` of each part.
fn parts(tx: &Value) -> Vec<(Option<&str>, &str, Option<&str>)> {
    tx["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["category_id"].as_str(),
                str_of(p, "amount"),
                p["note"].as_str(),
            )
        })
        .collect()
}

#[tokio::test]
async fn test_parts_are_created_edited_and_removed() {
    let f = Fixture::new("parts_crud").await;
    let created = f
        .create(json!({"amount": "-50.00", "parts": f.shop()}))
        .await;
    let expected = [
        (Some(f.groceries.as_str()), "-35.00", None),
        (Some(f.grooming.as_str()), "-15.00", Some("Shampoo")),
    ];
    assert_eq!(parts(&created), expected);
    let stored = f.stored(&created).await;
    assert_eq!(parts(&stored), expected);
    assert_eq!(stored["amount"], "-50.00");
    // A client that only knows `category_id` sees the largest part's.
    assert_eq!(stored["category_id"], json!(f.groceries));

    // The amount and the parts change together.
    let swapped = json!([
        {"category_id": f.grooming, "amount": "-40.00"},
        {"category_id": f.groceries, "amount": "-20.00"},
    ]);
    let edited = f
        .put(&created, json!({"amount": "-60.00", "parts": swapped}))
        .await;
    assert_status(&edited, 200);
    let edited: Value = extract_json(edited);
    assert_eq!(edited["category_id"], json!(f.grooming));
    assert_eq!(parts(&edited).len(), 2);
    assert_eq!(parts(&f.stored(&created).await)[0].1, "-40.00");

    // No parts: one category again.
    let whole = f
        .put(&created, json!({"parts": [], "category_id": f.groceries}))
        .await;
    assert_status(&whole, 200);
    let stored = f.stored(&created).await;
    assert_eq!(stored["parts"], json!([]));
    assert_eq!(stored["category_id"], json!(f.groceries));
    assert_eq!(stored["amount"], "-60.00");
}

#[tokio::test]
async fn test_parts_that_do_not_divide_the_amount_are_refused() {
    let f = Fixture::new("parts_refuse").await;
    let part = |amount: &str| json!({"category_id": f.groceries, "amount": amount});
    let long_note = json!({"category_id": f.groceries, "amount": "-35", "note": "é".repeat(256)});
    let cases = [
        (vec![part("-35"), part("-14.99")], "add up to -49.99"),
        (vec![part("-35"), part("-15.01")], "add up to -50.01"),
        (vec![part("-50")], "at least two"),
        (vec![part("-60"), part("10")], "same sign"),
        (vec![part("35"), part("15")], "same sign"),
        (vec![part("-50"), part("0")], "cannot be zero"),
        (vec![part("-35.001"), part("-14.999")], "finer than a cent"),
        (vec![long_note, part("-15")], "255 characters"),
        (vec![part("-1"); 51], "at most 50"),
    ];
    let whole = f
        .create(json!({"amount": "-50.00", "category_id": f.groceries}))
        .await;
    for (parts, reason) in cases {
        let created = f.post(json!({"amount": "-50.00", "parts": parts})).await;
        assert_status(&created, 422);
        assert!(message(created).contains(reason), "{reason}");
        let updated = f.put(&whole, json!({"parts": parts})).await;
        assert_status(&updated, 422);
        assert!(message(updated).contains(reason), "{reason}");
    }
    let all = f.get("transactions").await;
    assert_eq!(all, json!([f.stored(&whole).await]), "nothing was written");

    // The longest note counts characters, not bytes.
    let note = "é".repeat(255);
    let fits = json!([
        {"category_id": f.groceries, "amount": "-35", "note": note},
        part("-15"),
    ]);
    f.create(json!({"amount": "-50.00", "parts": fits})).await;
}

#[tokio::test]
async fn test_another_users_category_is_refused_in_a_part() {
    let f = Fixture::new("parts_owner").await;
    let other = Fixture::new("parts_other").await;
    let mut shop = f.shop();
    shop[1]["category_id"] = json!(other.grooming);

    let created = f.post(json!({"amount": "-50.00", "parts": shop})).await;
    assert_status(&created, 401);
    assert_eq!(f.get("transactions").await, json!([]));

    let whole = f.create(json!({"amount": "-50.00"})).await;
    assert_status(&f.put(&whole, json!({"parts": shop})).await, 401);
    assert_eq!(f.stored(&whole).await["parts"], json!([]));
}

/// An amount is never spread over the parts: it is refused until they add up to it.
#[tokio::test]
async fn test_changing_only_the_amount_of_a_divided_transaction_is_refused() {
    let f = Fixture::new("parts_amount").await;
    let tx = f
        .create(json!({"amount": "-50.00", "parts": f.shop()}))
        .await;
    for amount in ["-60.00", "50.00"] {
        let response = f
            .put(&tx, json!({"amount": amount, "title": "Changed"}))
            .await;
        assert_status(&response, 422);
        assert!(message(response).contains("add up to -50.00"));
    }
    let stored = f.stored(&tx).await;
    assert_eq!(stored["amount"], "-50.00");
    assert_eq!(stored["title"], "Supermarket");
    assert_eq!(parts(&stored), parts(&tx));
}

/// A client written before parts existed sends back everything it read, with a new title.
#[tokio::test]
async fn test_a_client_that_only_knows_category_id_keeps_the_parts() {
    let f = Fixture::new("parts_old_client").await;
    let tx = f
        .create(json!({"amount": "-50.00", "parts": f.shop()}))
        .await;
    let old_client = json!({
        "title": "Big shop", "amount": -50.0, "category_id": tx["category_id"],
    });
    assert_status(&f.put(&tx, old_client).await, 200);
    let stored = f.stored(&tx).await;
    assert_eq!(stored["title"], "Big shop");
    assert_eq!(parts(&stored), parts(&tx));

    for category in [json!(f.grooming), json!(null)] {
        let response = f.put(&tx, json!({"category_id": category})).await;
        assert_status(&response, 422);
        assert!(message(response).contains("divided between categories"));
    }
    assert_eq!(parts(&f.stored(&tx).await), parts(&tx));
}

#[tokio::test]
async fn test_budgets_and_reports_count_each_part_once() {
    let f = Fixture::new("parts_reports").await;
    f.create(json!({"amount": "-50.00", "parts": f.shop()}))
        .await;
    f.create(json!({"amount": "-10.00", "category_id": f.groceries}))
        .await;
    f.create(json!({"amount": "-4.00"})).await;
    let income = json!([
        {"category_id": f.groceries, "amount": "60.00"},
        {"category_id": null, "amount": "40.00"},
    ]);
    f.create(json!({"amount": "100.00", "parts": income})).await;

    let both = json!([f.groceries, f.grooming]);
    let groceries = json!({"category_ids": [f.groceries]});
    assert_eq!(f.budget(groceries).await, "45.00");
    let grooming = json!({"category_ids": [f.grooming]});
    assert_eq!(f.budget(grooming).await, "15.00");
    assert_eq!(f.budget(json!({"category_ids": both})).await, "60.00");
    assert_eq!(f.budget(json!({})).await, "64.00");

    assert_eq!(
        f.breakdown().await,
        owned(&[
            ("Groceries", "45.00"),
            ("Grooming", "15.00"),
            ("none", "4.00")
        ])
    );
    assert_eq!(f.month().await, ["100.00", "64.00"]);
    let today = Utc::now().date_naive();
    let trend = f
        .get(&format!("analytics/spending-trend?from={today}&to={today}"))
        .await;
    assert_eq!(trend[0]["amount"], "64.00");

    // A category left out of analysis takes only its own part with it.
    let path = format!("/api/v1/categories/{}", f.grooming);
    let excluded = json!({"is_excluded_from_analysis": true});
    assert_success(&put_authenticated(&f.server, &path, f.user.token(), &excluded).await);
    assert_eq!(f.month().await, ["100.00", "49.00"]);
    assert_eq!(f.budget(json!({})).await, "49.00");
    assert_eq!(
        f.breakdown().await,
        owned(&[("Groceries", "45.00"), ("none", "4.00")])
    );
}

/// What other people owe comes off every part in proportion, and the parts still add up to
/// exactly the user's share.
#[tokio::test]
async fn test_a_split_with_people_comes_off_each_part_in_proportion() {
    let f = Fixture::new("parts_split").await;
    let split = |amount: &str| json!([{"person_id": f.friend.id, "amount": amount}]);
    let tx = f
        .create(json!({"amount": "-50.00", "parts": f.shop(), "splits": split("20.00")}))
        .await;
    assert_eq!(tx["parts"][0]["user_share"], "21.00");
    assert_eq!(tx["parts"][1]["user_share"], "9.00");
    let groceries = json!({"category_ids": [f.groceries]});
    assert_eq!(f.budget(groceries).await, "21.00");
    let grooming = json!({"category_ids": [f.grooming]});
    assert_eq!(f.budget(grooming).await, "9.00");

    // Thirds of 10.00 with 3.33 owed: no cent is lost or invented.
    let thirds = json!([
        {"category_id": f.groceries, "amount": "-3.33"},
        {"category_id": f.grooming, "amount": "-3.33"},
        {"category_id": null, "amount": "-3.34"},
    ]);
    let tx = f
        .create(json!({"amount": "-10.00", "parts": thirds, "splits": split("3.33")}))
        .await;
    let shares: Vec<_> = tx["parts"].as_array().unwrap().iter().collect();
    let total: bigdecimal::BigDecimal = shares.iter().map(|p| dec(p, "user_share")).sum();
    assert_eq!(total, dec_str("6.67"));
    assert_eq!(f.budget(json!({})).await, "36.67");
}

#[tokio::test]
async fn test_a_category_filter_finds_a_part_and_says_what_it_counts() {
    let f = Fixture::new("parts_filter").await;
    let other = create_category(&f.server, f.user.token(), "Other").await;
    let other = str_of(&other, "id");
    let split = json!([{"person_id": f.friend.id, "amount": "20.00"}]);
    let divided = f
        .create(json!({"amount": "-50.00", "parts": f.shop(), "splits": split}))
        .await;
    let whole = f
        .create(json!({"amount": "-10.00", "category_id": f.groceries}))
        .await;
    let none = f.create(json!({"amount": "-4.00"})).await;
    let half = json!([
        {"category_id": null, "amount": "-1.00"},
        {"category_id": other, "amount": "-2.00"},
    ]);
    let half = f.create(json!({"amount": "-3.00", "parts": half})).await;

    let both = format!("{},{}", f.groceries, f.grooming);
    let grooming_or_none = format!("{},uncategorised", f.grooming);
    let cases = [
        (f.groceries.as_str(), vec![&divided, &whole]),
        (f.grooming.as_str(), vec![&divided]),
        (both.as_str(), vec![&divided, &whole]),
        ("uncategorised", vec![&none, &half]),
        (grooming_or_none.as_str(), vec![&divided, &none, &half]),
        (other, vec![&half]),
    ];
    for (filter, expected) in cases {
        let path = format!("/api/v1/transactions?category_id={filter}");
        let response = get_authenticated(&f.server, &path, f.user.token()).await;
        assert_eq!(
            response.header("X-Total-Count").to_str().unwrap(),
            expected.len().to_string(),
            "{filter}"
        );
        let found: Vec<Value> = extract_json(response);
        let mut found: Vec<&str> = found.iter().map(|t| str_of(t, "id")).collect();
        let mut expected: Vec<&str> = expected.iter().map(|t| str_of(t, "id")).collect();
        found.sort();
        expected.sort();
        assert_eq!(found, expected, "{filter}");
    }

    let matched = |list: &Value| {
        let row = list
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == divided["id"]);
        row.unwrap()["matched"].clone()
    };
    let list = f
        .get(&format!("transactions?category_id={}", f.grooming))
        .await;
    assert_eq!(
        matched(&list),
        json!({"amount": "-15.00", "user_share": "9.00"})
    );
    let list = f.get(&format!("transactions?category_id={both}")).await;
    assert_eq!(
        matched(&list),
        json!({"amount": "-50.00", "user_share": "30.00"})
    );
    assert_eq!(matched(&f.get("transactions").await), Value::Null);

    let divided_only = f.get("transactions?has_parts=true").await;
    assert_eq!(divided_only.as_array().unwrap().len(), 2);
    let others = f.get("transactions?has_parts=false").await;
    assert_eq!(others.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn test_a_transfer_and_parts_exclude_each_other() {
    let f = Fixture::new("parts_transfer").await;
    let token = f.user.token();
    let savings = create_account(&f.server, token, "Savings", "SAVINGS", "EUR").await;
    let savings = str_of(&savings, "id");
    let divided = f
        .create(json!({"amount": "-50.00", "parts": f.shop()}))
        .await;
    let convert = |tx: &Value| {
        format!(
            "/api/v1/transactions/{}/convert-to-transfer",
            str_of(tx, "id")
        )
    };

    let to_savings = json!({"account_id": savings});
    let refused = post_authenticated(&f.server, &convert(&divided), token, &to_savings).await;
    assert_status(&refused, 422);
    assert!(message(refused).contains("divided between categories"));

    // Nor can it be the other side of one.
    let now = Utc::now().to_rfc3339();
    let arrived = create_tx(&f.server, token, savings, 50.0, &now, None).await;
    let link = json!({"account_id": f.account, "counterpart_transaction_id": divided["id"]});
    let refused = post_authenticated(&f.server, &convert(&arrived), token, &link).await;
    assert_status(&refused, 422);
    assert!(message(refused).contains("divided between categories"));

    let leg = f
        .create(json!({"amount": "-50.00", "category_id": f.groceries}))
        .await;
    assert_success(&post_authenticated(&f.server, &convert(&leg), token, &to_savings).await);
    let refused = f.put(&leg, json!({"parts": f.shop()})).await;
    assert_status(&refused, 422);
    assert!(message(refused).contains("transfer"));
    let stored = f.stored(&leg).await;
    assert_eq!(stored["parts"], json!([]));
    assert_eq!(stored["category_id"], json!(f.groceries));
}

/// The rule for a whole transaction: it stays, and what it had the category for becomes
/// uncategorised.
#[tokio::test]
async fn test_deleting_a_category_leaves_its_part_uncategorised() {
    let f = Fixture::new("parts_category").await;
    let tx = f
        .create(json!({"amount": "-50.00", "parts": f.shop()}))
        .await;
    f.delete(&format!("categories/{}", f.groceries)).await;

    let stored = f.stored(&tx).await;
    assert_eq!(
        parts(&stored),
        [
            (None, "-35.00", None),
            (Some(f.grooming.as_str()), "-15.00", Some("Shampoo")),
        ]
    );
    assert_eq!(stored["category_id"], json!(f.grooming));
    assert_eq!(
        f.breakdown().await,
        owned(&[("none", "35.00"), ("Grooming", "15.00")])
    );
}

#[tokio::test]
async fn test_trash_and_restore_keep_the_parts() {
    let f = Fixture::new("parts_trash").await;
    let tx = f
        .create(json!({"amount": "-50.00", "parts": f.shop()}))
        .await;
    let path = format!("transactions/{}", str_of(&tx, "id"));
    f.delete(&path).await;
    assert_eq!(f.breakdown().await, []);
    let trash = f.get("transactions?is_deleted=true").await;
    assert_eq!(parts(&trash[0]), parts(&tx));

    let restore = format!("/api/v1/{path}/restore");
    let restored = post_authenticated(&f.server, &restore, f.user.token(), &json!({})).await;
    assert_status(&restored, 200);
    let restored: Value = extract_json(restored);
    assert_eq!(parts(&restored), parts(&tx));
    assert_eq!(f.breakdown().await.len(), 2);

    f.delete(&path).await;
    f.delete(&format!("{path}?is_permanent=true")).await;
    assert_eq!(f.get("transactions?is_deleted=true").await, json!([]));
}

/// What somebody else paid has parts too. Its details can change the amount, so new parts
/// are saved with them or not at all.
#[tokio::test]
async fn test_a_bill_someone_else_paid_can_be_divided() {
    let f = Fixture::new("parts_debt").await;
    let body = json!({
        "payer_person_id": f.friend.id, "currency": "EUR", "title": "Shop", "amount": -50.0,
        "date": Utc::now(), "parts": f.shop(),
    });
    let token = f.user.token();
    let tx = post_authenticated(&f.server, "/api/v1/debt-transactions", token, &body).await;
    assert_status(&tx, 201);
    let tx: Value = extract_json(tx);
    assert_eq!(parts(&tx).len(), 2);
    assert_eq!(f.breakdown().await.len(), 2);

    let details = json!({"total_cost": 100.0, "expense_participants": [
        {"name": "You", "paid_share": "0.00", "owed_share": "60.00"},
        {"name": "Friend", "external_user_id": "7", "paid_share": "100.00", "owed_share": "40.00"},
    ]});
    let refused = f.put(&tx, json!({"expense_details": details})).await;
    assert_status(&refused, 422);
    let stored = f.stored(&tx).await;
    assert_eq!(stored["amount"], "-50.00");
    assert_eq!(stored["debt_metadata"]["total_cost"], "50.00");

    let new_parts = json!([
        {"category_id": f.groceries, "amount": "-45.00"},
        {"category_id": f.grooming, "amount": "-15.00"},
    ]);
    let saved = f
        .put(
            &tx,
            json!({"expense_details": details, "parts": new_parts, "amount": -60.0,
                   "category_id": f.grooming}),
        )
        .await;
    assert_status(&saved, 200);
    let stored = f.stored(&tx).await;
    assert_eq!(stored["amount"], "-60.00");
    assert_eq!(parts(&stored)[0].1, "-45.00");
    assert_eq!(stored["splits"][0]["amount"], "-60.00");
}

/// The bank sends the whole payment: it still matches, and linking it changes nothing.
#[tokio::test]
async fn test_a_bank_sync_matches_a_divided_transaction_and_keeps_its_parts() {
    let bank = Bank::new("parts_bank").await;
    let shop = create_category(&bank.server, &bank.token, "Shop").await;
    let id = bank
        .add(bank.account.id, "Shop", "-50.00", "2026-09-10T10:00:00Z")
        .await;
    let path = format!("/api/v1/transactions/{id}");
    let divided = json!({"parts": [
        {"category_id": shop["id"], "amount": "-35.00"},
        {"category_id": null, "amount": "-15.00"},
    ]});
    let saved = put_authenticated(&bank.server, &path, &bank.token, &divided).await;
    assert_status(&saved, 200);
    let saved: Value = extract_json(saved);

    let job = bank.job(&[("b1", "-50.00", "2026-09-10T12:00:00Z")]);
    let matches = serde_json::to_value(bank.matches(job).await).unwrap();
    assert!(matches.to_string().contains(&id.to_string()), "{matches}");
    bank.submit(&[], &[("b1", id)]).await;

    let all = bank.transactions().await;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0]["parts"], saved["parts"]);
    assert_eq!(all[0]["amount"], "-50.00");
}

/// An import can't divide its rows. It says so instead of dropping the parts.
#[tokio::test]
async fn test_an_import_row_with_parts_is_refused() {
    let f = Fixture::new("parts_import").await;
    let row = json!({
        "account_id": f.account, "title": "Shop", "amount": "-50.00", "date": Utc::now(),
        "parts": f.shop(),
    });
    let body = json!({"account_id": f.account, "transactions": [row]});
    let path = "/api/v1/transactions/bulk-create";
    let refused = post_authenticated(&f.server, path, f.user.token(), &body).await;
    assert_status(&refused, 422);
    assert!(message(refused).contains("Shop"));
    assert_eq!(f.get("transactions").await, json!([]));
}
