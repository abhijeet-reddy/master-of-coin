//! Importing a row as one side of a transfer (#184): `transactions[].transfer`
//! on POST /api/v1/transactions/bulk-create, for CSV and bank rows.

use super::test_bank_links::{Bank, DAY, connect};
use super::v2_helpers::create_account;
use crate::common::*;
use axum_test::TestResponse;
use diesel::prelude::*;
use master_of_coin_backend::schema::transactions;
use serde_json::{Value, json};
use uuid::Uuid;

fn id_of(v: &Value) -> Uuid {
    v["id"].as_str().unwrap().parse().unwrap()
}

fn row(title: &str, amount: &str, transfer: Option<Value>) -> Value {
    let mut row = json!({
        "account_id": Uuid::nil(), "title": title, "amount": amount, "date": DAY, "notes": "from the statement",
    });
    if let Some(transfer) = transfer {
        row["transfer"] = transfer;
    }
    row
}

impl Bank {
    async fn account_in(&self, name: &str, currency: &str) -> Uuid {
        id_of(&create_account(&self.server, &self.token, name, "SAVINGS", currency).await)
    }

    /// Import into the bank account. With `external_ids` the rows are bank rows.
    async fn import(&self, rows: Vec<Value>, external_ids: Option<&[&str]>) -> TestResponse {
        let mut body = json!({ "account_id": self.account.id, "transactions": rows });
        if let Some(ids) = external_ids {
            body["bank_sync_metadata"] = json!({
                "bank_provider_id": self.provider_id, "external_transaction_ids": ids,
            });
        }
        post_authenticated(
            &self.server,
            "/api/v1/transactions/bulk-create",
            &self.token,
            &body,
        )
        .await
    }

    async fn imported(&self, rows: Vec<Value>, external_ids: Option<&[&str]>) -> Value {
        let resp = self.import(rows, external_ids).await;
        assert_status(&resp, 200);
        extract_json::<Value>(resp)["data"].clone()
    }

    async fn on(&self, account: Uuid) -> Vec<Value> {
        let path = format!("/api/v1/transactions?account_id={account}");
        self.get(&path).await.as_array().unwrap().clone()
    }

    /// The refusal text of an import that must leave everything as it was.
    async fn refused(
        &self,
        status: u16,
        rows: Vec<Value>,
        external_ids: Option<&[&str]>,
    ) -> String {
        let before = (self.everything().await, self.links());
        let resp = self.import(rows, external_ids).await;
        assert_status(&resp, status);
        let error: Value = extract_json(resp);
        assert_eq!((self.everything().await, self.links()), before);
        error["error"].as_str().unwrap().to_string()
    }
}

#[tokio::test]
async fn test_bank_row_out_creates_one_linked_pair_and_keeps_the_bank_link() {
    let b = Bank::new("it1").await;
    let savings = b.account_in("Savings", "USD").await;
    let rows = vec![
        row(
            "Rent pot",
            "-250.00",
            Some(json!({ "account_id": savings })),
        ),
        row("Lunch", "-9.50", None),
    ];
    let data = b.imported(rows, Some(&["out", "lunch"])).await;
    assert_eq!(
        (&data["created"], &data["transfers"]),
        (&json!(2), &json!(1))
    );

    let mine = b.transactions().await;
    let out = mine.iter().find(|t| t["title"] == "Rent pot").unwrap();
    let theirs = b.on(savings).await;
    assert_eq!((mine.len(), theirs.len()), (2, 1));
    assert_eq!(theirs[0]["amount"], "250.00");
    assert_eq!(theirs[0]["title"], "Transfer from Current");
    assert_eq!(theirs[0]["date"], out["date"]);
    assert_eq!(out["transfer_info"]["linked_account_name"], "Savings");
    assert_eq!(
        out["transfer_info"]["transfer_id"],
        theirs[0]["transfer_info"]["transfer_id"]
    );

    // The next sync of this account shows both rows as imported.
    let job = b.job(&[("out", "-250", DAY), ("lunch", "-9.5", DAY)]);
    let report = b.get(&format!("/api/v1/bank-providers/sync/{job}")).await;
    assert_eq!(report["result"]["summary"]["already_imported"], 2);

    // Importing the same review again adds no second pair.
    let rows = vec![row(
        "Rent pot",
        "-250.00",
        Some(json!({ "account_id": savings })),
    )];
    let again = b.imported(rows, Some(&["out"])).await;
    assert_eq!(
        (&again["created"], &again["transfers"]),
        (&json!(0), &json!(0))
    );
    assert_eq!(b.on(savings).await.len(), 1);
}

#[tokio::test]
async fn test_csv_row_in_comes_from_the_other_account() {
    let b = Bank::new("it2").await;
    let savings = b.account_in("Savings", "USD").await;
    let rows = vec![
        row("Coffee", "-3.00", None),
        row(
            "Top up",
            "80.00",
            Some(json!({ "account_id": savings, "counterpart_amount": 81.5 })),
        ),
    ];
    let data = b.imported(rows, None).await;
    let titles: Vec<&Value> = data["transactions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| &t["title"])
        .collect();
    assert_eq!(titles, ["Coffee", "Top up"], "request order");
    assert_eq!(data["transfers"], 1);

    let theirs = b.on(savings).await;
    assert_eq!(theirs.len(), 1);
    assert_eq!(theirs[0]["amount"], "-81.50", "legs may differ");
    assert_eq!(theirs[0]["title"], "Transfer to Current");
    assert!(b.links().is_empty());
}

#[tokio::test]
async fn test_different_currencies_need_the_other_amount() {
    let b = Bank::new("it3").await;
    let pounds = b.account_in("Pounds", "GBP").await;
    let error = b
        .refused(
            422,
            vec![
                row("Lunch", "-9.50", None),
                row("To UK", "-100", Some(json!({ "account_id": pounds }))),
            ],
            None,
        )
        .await;
    assert!(error.starts_with("To UK: "), "{error}");

    let transfer = json!({ "account_id": pounds, "counterpart_amount": 85.47 });
    b.imported(vec![row("To UK", "-100", Some(transfer))], Some(&["fx"]))
        .await;
    assert_eq!(b.on(pounds).await[0]["amount"], "85.47");
}

#[tokio::test]
async fn test_linking_an_existing_counterpart_creates_nothing_there() {
    let b = Bank::new("it4").await;
    let savings = b.account_in("Savings", "USD").await;
    let there = b.add(savings, "Typed by hand", "250.00", DAY).await;

    let transfer = json!({ "account_id": savings, "counterpart_transaction_id": there });
    for (title, ids) in [("Bank", Some(&["x"][..])), ("CSV", None)] {
        let there = if ids.is_some() {
            transfer.clone()
        } else {
            let second = b.add(savings, "Second", "250.00", DAY).await;
            json!({ "account_id": savings, "counterpart_transaction_id": second })
        };
        let data = b
            .imported(vec![row(title, "-250.00", Some(there))], ids)
            .await;
        assert_eq!(data["transfers"], 1);
    }
    let theirs = b.on(savings).await;
    assert_eq!(theirs.len(), 2, "only the two typed by hand");
    for t in &theirs {
        assert_eq!(t["transfer_info"]["linked_account_name"], "Current");
        assert_eq!(t["notes"], "typed by hand");
    }
    assert_eq!(b.transactions().await.len(), 2);
}

#[tokio::test]
async fn test_the_other_accounts_sync_can_link_to_the_leg_this_import_made() {
    let mut b = Bank::new("it5").await;
    let savings = b.account_in("Savings", "USD").await;
    let transfer = json!({ "account_id": savings });
    b.imported(vec![row("Out", "-250.00", Some(transfer))], Some(&["out"]))
        .await;
    let leg = id_of(&b.on(savings).await[0]);

    // Now the savings account's own bank connection returns the same movement.
    b.provider_id = connect(b.user_id, savings).await;
    b.account.id = savings;
    let job = b.job(&[("in", "250", "2026-12-11T00:00:00Z")]);
    let found = b.matches(job).await.matches;
    assert_eq!(found[0].candidates[0].transaction_id, leg);
    assert_eq!(b.submit(&[], &[("in", leg)]).await["linked"], 1);
    assert_eq!(b.on(savings).await.len(), 1);
}

#[tokio::test]
async fn test_new_leg_takes_the_rows_category_and_a_linked_one_keeps_its_own() {
    let b = Bank::new("it6").await;
    let savings = b.account_in("Savings", "USD").await;
    let category = super::v2_helpers::create_category(&b.server, &b.token, "Transfer").await;
    let mut created = row("New", "-10.00", Some(json!({ "account_id": savings })));
    created["category_id"] = category["id"].clone();
    let there = b.add(savings, "Mine", "20.00", DAY).await;
    let mut linked = row(
        "Linked",
        "-20.00",
        Some(json!({ "account_id": savings, "counterpart_transaction_id": there })),
    );
    linked["category_id"] = category["id"].clone();
    b.imported(vec![created, linked], None).await;

    let theirs = b.on(savings).await;
    let by_amount = |a: &str| theirs.iter().find(|t| t["amount"] == a).unwrap();
    assert_eq!(by_amount("10.00")["category_id"], category["id"]);
    assert!(by_amount("20.00")["category_id"].is_null());
}

#[tokio::test]
async fn test_a_counterpart_that_cannot_be_linked_stops_the_whole_import() {
    let b = Bank::new("it7").await;
    let stranger = Bank::new("it7b").await;
    let savings = b.account_in("Savings", "USD").await;
    let theirs = stranger
        .add(stranger.account.id, "Theirs", "50.00", DAY)
        .await;
    let same_sign = b.add(savings, "Same sign", "-50.00", DAY).await;
    let elsewhere = b.add(b.account.id, "Elsewhere", "50.00", DAY).await;
    let trashed = b.add(savings, "Trashed", "50.00", DAY).await;
    let path = format!("/api/v1/transactions/{trashed}");
    assert_status(&delete_authenticated(&b.server, &path, &b.token).await, 200);
    let once = b.add(savings, "Once", "50.00", DAY).await;

    let link = |id: Uuid| {
        row(
            "Pot",
            "-50.00",
            Some(json!({ "account_id": savings, "counterpart_transaction_id": id })),
        )
    };
    let lunch = || row("Lunch", "-9.50", None);
    for (status, id, text) in [
        (404, Uuid::new_v4(), "not found"),
        (404, trashed, "not found"),
        (401, theirs, "does not belong"),
        (422, same_sign, "opposite sign"),
        (422, elsewhere, "not in the chosen account"),
    ] {
        for ids in [None, Some(&["a", "b"][..])] {
            let error = b.refused(status, vec![lunch(), link(id)], ids).await;
            assert!(
                error.starts_with("Pot: ") && error.contains(text),
                "{error}"
            );
        }
    }
    // Two rows can't share one counterpart.
    for ids in [None, Some(&["a", "b"][..])] {
        let error = b.refused(422, vec![link(once), link(once)], ids).await;
        assert!(error.contains("already part of a transfer"), "{error}");
    }
    // The account itself: the row's own, or somebody else's.
    for (status, account) in [(422, b.account.id), (401, stranger.account.id)] {
        let bad = row("Pot", "-50.00", Some(json!({ "account_id": account })));
        b.refused(status, vec![lunch(), bad], Some(&["a", "b"]))
            .await;
    }
}

#[tokio::test]
async fn test_a_failed_write_leaves_no_half_made_transfer() {
    let b = Bank::new("it8").await;
    let savings = b.account_in("Savings", "USD").await;
    let rows = || {
        vec![
            row("Lunch", "-9.50", None),
            row("Pot", "-50.00", Some(json!({ "account_id": savings }))),
        ]
    };
    // The transfers row is the very last write.
    let _fail = InjectedWriteFailure::new(
        &get_test_db_pool(),
        "INSERT",
        "transfers",
        &format!(
            "(SELECT user_id FROM transactions WHERE id = NEW.from_transaction_id) = '{}'",
            b.user_id
        ),
    );
    b.refused(500, rows(), None).await;
    b.refused(500, rows(), Some(&["a", "b"])).await;

    let mut conn = get_test_db_pool().get().unwrap();
    let left: i64 = transactions::table
        .filter(transactions::user_id.eq(b.user_id))
        .count()
        .get_result(&mut conn)
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn test_imported_transfers_are_not_income_or_spending() {
    let b = Bank::new("it9").await;
    let from = id_of(&create_account(&b.server, &b.token, "Main", "CHECKING", "EUR").await);
    let to = b.account_in("Pot", "EUR").await;
    let now = chrono::Utc::now().to_rfc3339();
    let transfer = Some(json!({ "account_id": to }));
    let mut rows = vec![
        row("Lunch", "-9.50", None),
        row("Out", "-250.00", transfer.clone()),
        row("In", "40.00", transfer),
    ];
    for r in &mut rows {
        r["date"] = json!(now);
    }
    let body = json!({ "account_id": from, "transactions": rows });
    let resp = post_authenticated(
        &b.server,
        "/api/v1/transactions/bulk-create",
        &b.token,
        &body,
    )
    .await;
    assert_status(&resp, 200);

    let months = b.get("/api/v1/analytics/monthly?months=1").await;
    assert_eq!(
        (&months[0]["income"], &months[0]["spend"]),
        (&json!("0.00"), &json!("9.50"))
    );
}

#[tokio::test]
async fn test_two_imports_at_once_cannot_take_the_same_counterpart() {
    let b = Bank::new("it10").await;
    let savings = b.account_in("Savings", "USD").await;
    let there = b.add(savings, "Typed by hand", "50.00", DAY).await;
    let rows = || {
        let transfer = json!({ "account_id": savings, "counterpart_transaction_id": there });
        vec![row("Pot", "-50.00", Some(transfer))]
    };
    let (one, two) = tokio::join!(b.import(rows(), None), b.import(rows(), Some(&["x"])));
    let mut statuses = [one.status_code().as_u16(), two.status_code().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 422]);
    assert_eq!(b.transactions().await.len(), 1);
}
