//! Linking bank rows to transactions that already exist (#183).
//!
//! Tests cover:
//! - GET /api/v1/bank-providers/sync/:job_id/matches: same-day and a-few-days
//!   candidates, transfer legs, several candidates, what is left out, and access
//! - POST /api/v1/transactions/bulk-create with `bank_sync_metadata.links`:
//!   link, import as new, skip, and every reason a link is refused

use crate::common::*;
use axum_test::TestServer;
use chrono::Utc;
use diesel::prelude::*;
use master_of_coin_backend::{
    models::{AccountResponse, background_job::NewBackgroundJob, bank_sync::BankMatchesResponse},
    repositories::background_job::BackgroundJobRepository,
    schema::bank_sync_records,
    services::bank_sync_service,
    types::{ConfidenceLevel, JobStatus, JobType},
    utils::encryption,
};
use serde_json::{Value, json};
use uuid::Uuid;

/// A user with one account that has a bank connection.
pub(super) struct Bank {
    pub server: TestServer,
    pub token: String,
    pub user_id: Uuid,
    pub account: AccountResponse,
    pub provider_id: Uuid,
    _cleanup: UserCleanup,
}

pub(super) async fn connect(user_id: Uuid, account_id: Uuid) -> Uuid {
    let creds = json!({
        "access_token": "token-1",
        "refresh_token": "refresh-1",
        "token_expires_at": (Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
    });
    let creds = Value::String(encryption::encrypt_credentials(&creds).unwrap());
    bank_sync_service::store_connection(&get_test_db_pool(), user_id, account_id, creds)
        .await
        .unwrap()
        .id
}

impl Bank {
    pub async fn new(label: &str) -> Self {
        Self::with_server(create_test_server().await, label).await
    }

    /// The same on a server of the test's own.
    pub async fn with_server(server: TestServer, label: &str) -> Self {
        let suffix = format!("{label}_{}", Utc::now().timestamp_nanos_opt().unwrap());
        let auth = register_unique_test_user(&server, &suffix).await;
        let cleanup = UserCleanup {
            pool: get_test_db_pool(),
            user_id: auth.user.id,
        };
        let account = create_test_account(&server, &auth.token, "Current").await;
        let provider_id = connect(auth.user.id, account.id).await;
        Bank {
            server,
            token: auth.token,
            user_id: auth.user.id,
            account,
            provider_id,
            _cleanup: cleanup,
        }
    }

    /// Add a transaction by hand and return its id.
    pub async fn add(&self, account_id: Uuid, title: &str, amount: &str, date: &str) -> Uuid {
        let body = json!({
            "account_id": account_id, "title": title, "amount": amount, "date": date,
            "notes": "typed by hand",
        });
        let resp =
            post_authenticated(&self.server, "/api/v1/transactions", &self.token, &body).await;
        assert_status(&resp, 201);
        let created: Value = extract_json(resp);
        created["id"].as_str().unwrap().parse().unwrap()
    }

    /// A finished bank sync job that returned these `(external id, amount, date)` rows.
    pub fn job(&self, rows: &[(&str, &str, &str)]) -> Uuid {
        let transactions: Vec<Value> = rows
            .iter()
            .map(|(id, amount, date)| {
                json!({
                    "external_id": id, "description": format!("BANK {id}"), "amount": amount,
                    "currency": "USD", "date": date, "transaction_type": "DEBIT",
                    "merchant_name": null, "category": null, "already_imported": false,
                })
            })
            .collect();
        self.job_with(transactions)
    }

    /// A finished bank sync job that returned exactly these rows.
    pub fn job_with(&self, transactions: Vec<Value>) -> Uuid {
        let total = transactions.len();
        let pool = get_test_db_pool();
        let job = BackgroundJobRepository::create_job(
            &pool,
            NewBackgroundJob {
                user_id: self.user_id,
                job_type: JobType::BankSync,
                status: JobStatus::Pending,
                previous_job_id: None,
                input: None,
            },
        )
        .unwrap();
        let result = json!({
            "provider_type": "TRUELAYER", "account_name": "ext-1",
            "bank_provider_id": self.provider_id, "account_id": self.account.id,
            "balance": null, "transactions": transactions,
            "summary": { "total_fetched": total, "already_imported": 0, "new_transactions": total },
        });
        BackgroundJobRepository::update_completed(&pool, job.id, result).unwrap();
        job.id
    }

    pub async fn matches(&self, job_id: Uuid) -> BankMatchesResponse {
        let path = format!("/api/v1/bank-providers/sync/{job_id}/matches");
        let resp = get_authenticated(&self.server, &path, &self.token).await;
        assert_status(&resp, 200);
        extract_json(resp)
    }

    /// Submit the review: rows to create, and `(external id, transaction)` links.
    pub async fn submit(&self, new: &[(&str, &str, &str)], links: &[(&str, Uuid)]) -> Value {
        let transactions: Vec<Value> = new
            .iter()
            .map(|(id, amount, date)| {
                json!({ "account_id": self.account.id, "title": format!("New {id}"), "amount": amount, "date": date })
            })
            .collect();
        let body = json!({
            "account_id": self.account.id,
            "transactions": transactions,
            "bank_sync_metadata": {
                "bank_provider_id": self.provider_id,
                "external_transaction_ids": new.iter().map(|r| r.0).collect::<Vec<_>>(),
                "links": links
                    .iter()
                    .map(|(id, txn)| json!({ "external_transaction_id": id, "transaction_id": txn }))
                    .collect::<Vec<_>>(),
            },
        });
        let resp = post_authenticated(
            &self.server,
            "/api/v1/transactions/bulk-create",
            &self.token,
            &body,
        )
        .await;
        assert_status(&resp, 200);
        extract_json::<Value>(resp)["data"].clone()
    }

    pub async fn get(&self, path: &str) -> Value {
        let resp = get_authenticated(&self.server, path, &self.token).await;
        assert_status(&resp, 200);
        extract_json(resp)
    }

    pub async fn transactions(&self) -> Vec<Value> {
        let path = format!("/api/v1/transactions?account_id={}", self.account.id);
        self.get(&path).await.as_array().unwrap().clone()
    }

    /// The transactions and accounts exactly as the API shows them.
    pub async fn everything(&self) -> (Value, Value) {
        (
            self.get("/api/v1/transactions").await,
            self.get("/api/v1/accounts").await,
        )
    }

    /// external id → linked transaction, sorted.
    pub fn links(&self) -> Vec<(String, Option<Uuid>)> {
        let mut conn = get_test_db_pool().get().unwrap();
        bank_sync_records::table
            .filter(bank_sync_records::bank_provider_id.eq(self.provider_id))
            .order(bank_sync_records::external_transaction_id)
            .select((
                bank_sync_records::external_transaction_id,
                bank_sync_records::transaction_id,
            ))
            .load(&mut conn)
            .unwrap()
    }
}

fn link_error(data: &Value) -> &str {
    let errors = data["link_errors"].as_array().expect("link_errors");
    assert_eq!(errors.len(), 1, "{data}");
    errors[0]["error"].as_str().unwrap()
}

pub(super) const DAY: &str = "2026-12-10T00:00:00Z";

#[tokio::test]
async fn test_matches_label_same_day_strong_and_nearby_days_weak() {
    let b = Bank::new("m1").await;
    let same_day = b
        .add(b.account.id, "Groceries", "-42.10", "2026-12-10T18:30:00Z")
        .await;
    let three_days = b
        .add(b.account.id, "Shoes", "-60.00", "2026-12-07T09:00:00Z")
        .await;
    b.add(b.account.id, "Too old", "-75.00", "2026-12-04T09:00:00Z")
        .await;
    b.add(b.account.id, "Cent off", "-19.99", DAY).await;
    let job = b.job(&[
        ("same", "-42.1", DAY),
        ("near", "-60", DAY),
        ("six-days", "-75", DAY),
        ("cent", "-20", DAY),
        ("sign", "42.1", DAY),
    ]);

    let found = b.matches(job).await.matches;
    let ids: Vec<&str> = found.iter().map(|m| m.external_id.as_str()).collect();
    assert_eq!(ids, ["same", "near"], "only rows with a candidate");

    let c = &found[0].candidates[0];
    assert_eq!((c.transaction_id, c.days_apart), (same_day, 0));
    assert_eq!(c.confidence, ConfidenceLevel::Medium);
    assert_eq!(
        (c.title.as_str(), c.amount.as_str()),
        ("Groceries", "-42.10")
    );
    let c = &found[1].candidates[0];
    assert_eq!((c.transaction_id, c.days_apart), (three_days, 3));
    assert_eq!(c.confidence, ConfidenceLevel::Low);
}

#[tokio::test]
async fn test_matches_list_every_candidate_closest_first() {
    let b = Bank::new("m2").await;
    let far = b
        .add(b.account.id, "Coffee Mon", "-3.00", "2026-12-08T09:00:00Z")
        .await;
    let near = b
        .add(b.account.id, "Coffee Thu", "-3.00", "2026-12-10T09:00:00Z")
        .await;
    let found = b.matches(b.job(&[("c", "-3", DAY)])).await.matches;
    let ids: Vec<Uuid> = found[0]
        .candidates
        .iter()
        .map(|c| c.transaction_id)
        .collect();
    assert_eq!(ids, [near, far]);
}

#[tokio::test]
async fn test_matches_leave_out_linked_deleted_and_other_account_rows() {
    let b = Bank::new("m3").await;
    let other = create_test_account(&b.server, &b.token, "Other").await;
    let linked = b.add(b.account.id, "Linked", "-10.00", DAY).await;
    let trashed = b.add(b.account.id, "Trashed", "-11.00", DAY).await;
    b.add(other.id, "Elsewhere", "-12.00", DAY).await;
    let path = format!("/api/v1/transactions/{trashed}");
    assert_status(&delete_authenticated(&b.server, &path, &b.token).await, 200);
    assert_eq!(b.submit(&[], &[("first", linked)]).await["linked"], 1);

    // "first" is imported now, so it is not asked about either.
    let job = b.job(&[
        ("first", "-10", DAY),
        ("second", "-10", DAY),
        ("trash", "-11", DAY),
        ("other", "-12", DAY),
    ]);
    assert!(b.matches(job).await.matches.is_empty());
}

#[tokio::test]
async fn test_matches_are_private_to_the_jobs_owner() {
    let b = Bank::new("m4a").await;
    let stranger = Bank::new("m4b").await;
    let job = b.job(&[("x", "-1", DAY)]);
    let path = format!("/api/v1/bank-providers/sync/{job}/matches");
    let resp = get_authenticated(&stranger.server, &path, &stranger.token).await;
    assert_status(&resp, 404);
}

#[tokio::test]
async fn test_link_writes_only_the_bank_link() {
    let b = Bank::new("l1").await;
    let existing = b.add(b.account.id, "Groceries", "-42.10", DAY).await;
    let before = b.everything().await;

    let data = b.submit(&[], &[("t-1", existing)]).await;
    assert_eq!((&data["created"], &data["linked"]), (&json!(0), &json!(1)));
    assert!(data.get("link_errors").is_none(), "{data}");

    assert_eq!(b.everything().await, before, "nothing else changed");
    assert_eq!(b.links(), [("t-1".to_string(), Some(existing))]);

    // Any report of this row, old job or new sync, now says it is imported.
    let job = b.job(&[("t-1", "-42.1", DAY)]);
    let report = b.get(&format!("/api/v1/bank-providers/sync/{job}")).await;
    assert_eq!(
        report["result"]["transactions"][0]["already_imported"],
        true
    );
    assert_eq!(report["result"]["summary"]["new_transactions"], 0);
}

#[tokio::test]
async fn test_linked_transfer_leg_stays_in_its_transfer() {
    let b = Bank::new("l2").await;
    let savings = create_test_account(&b.server, &b.token, "Savings").await;
    let body = json!({
        "from_account_id": b.account.id, "to_account_id": savings.id,
        "from_amount": 250.0, "date": DAY,
    });
    let resp = post_authenticated(&b.server, "/api/v1/transfers", &b.token, &body).await;
    assert_status(&resp, 201);
    let transfer: Value = extract_json(resp);
    let leg: Uuid = transfer["from_transaction"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let before = b.everything().await;

    let found = b.matches(b.job(&[("t", "-250", DAY)])).await.matches;
    let candidate = &found[0].candidates[0];
    assert_eq!(candidate.transaction_id, leg);
    let info = candidate.transfer_info.as_ref().expect("shown as transfer");
    assert_eq!(info.linked_account_name, "Savings");

    assert_eq!(b.submit(&[], &[("t", leg)]).await["linked"], 1);
    assert_eq!(b.everything().await, before);
}

#[tokio::test]
async fn test_import_as_new_and_skip_still_work_next_to_a_match() {
    let b = Bank::new("l3").await;
    let existing = b.add(b.account.id, "Lunch", "-9.50", DAY).await;

    // Two genuine payments that look like "Lunch" are imported, "skip" is not sent.
    let data = b
        .submit(&[("n-1", "-9.50", DAY), ("n-2", "-9.50", DAY)], &[])
        .await;
    assert_eq!((&data["created"], &data["linked"]), (&json!(2), &json!(0)));
    assert_eq!(b.transactions().await.len(), 3);
    assert!(b.links().iter().all(|(_, txn)| *txn != Some(existing)));

    let job = b.job(&[("n-1", "-9.5", DAY), ("skip", "-9.5", DAY)]);
    let report = b.get(&format!("/api/v1/bank-providers/sync/{job}")).await;
    let rows = &report["result"]["transactions"];
    assert_eq!(rows[0]["already_imported"], true);
    assert_eq!(rows[1]["already_imported"], false, "skipped row stays new");
}

#[tokio::test]
async fn test_one_submit_can_link_one_twin_and_import_the_other() {
    let b = Bank::new("l4").await;
    let existing = b.add(b.account.id, "Coffee", "-3.00", DAY).await;
    let data = b
        .submit(&[("twin-2", "-3.00", DAY)], &[("twin-1", existing)])
        .await;
    assert_eq!((&data["created"], &data["linked"]), (&json!(1), &json!(1)));
    assert_eq!(b.transactions().await.len(), 2);
}

#[tokio::test]
async fn test_one_transaction_cannot_take_two_bank_rows() {
    let b = Bank::new("l5").await;
    let existing = b.add(b.account.id, "Coffee", "-3.00", DAY).await;

    let data = b.submit(&[], &[("a", existing), ("b", existing)]).await;
    assert_eq!(data["linked"], 1);
    assert_eq!(data["link_errors"][0]["external_transaction_id"], "b");
    assert!(link_error(&data).contains("another bank transaction"));

    let data = b.submit(&[], &[("c", existing)]).await;
    assert_eq!(data["linked"], 0);
    assert!(link_error(&data).contains("another bank transaction"));
    assert_eq!(b.links(), [("a".to_string(), Some(existing))]);
}

#[tokio::test]
async fn test_link_is_refused_when_the_transaction_was_deleted_after_the_review() {
    let b = Bank::new("l6").await;
    let existing = b.add(b.account.id, "Gone", "-5.00", DAY).await;
    let path = format!("/api/v1/transactions/{existing}");
    assert_status(&delete_authenticated(&b.server, &path, &b.token).await, 200);

    let data = b
        .submit(&[("fresh", "-8.00", DAY)], &[("t", existing)])
        .await;
    assert!(link_error(&data).contains("in the trash"));
    assert_eq!(data["created"], 1, "the other rows still go through");
    assert_eq!(b.links().len(), 1);
}

#[tokio::test]
async fn test_link_is_refused_for_another_users_or_accounts_transaction() {
    let b = Bank::new("l7a").await;
    let stranger = Bank::new("l7b").await;
    let theirs = stranger
        .add(stranger.account.id, "Theirs", "-5.00", DAY)
        .await;
    let other = create_test_account(&b.server, &b.token, "Other").await;
    let elsewhere = b.add(other.id, "Elsewhere", "-5.00", DAY).await;

    let data = b.submit(&[], &[("t", theirs)]).await;
    // Same words as an id that does not exist, so nothing leaks.
    assert_eq!(
        link_error(&data),
        link_error(&b.submit(&[], &[("t", Uuid::new_v4())]).await)
    );
    assert!(link_error(&data).contains("not found"));

    let data = b.submit(&[], &[("t", elsewhere)]).await;
    assert!(link_error(&data).contains("another account"));
    assert!(b.links().is_empty());
}

#[tokio::test]
async fn test_submitting_the_same_review_twice_changes_nothing() {
    let b = Bank::new("l8").await;
    let existing = b.add(b.account.id, "Coffee", "-3.00", DAY).await;
    let new = [("n", "-7.00", DAY)];
    let links = [("t", existing)];

    // At the same moment, then once more.
    let (one, two) = tokio::join!(b.submit(&new, &links), b.submit(&new, &links));
    let sum = |k: &str| one[k].as_u64().unwrap() + two[k].as_u64().unwrap();
    assert_eq!((sum("created"), sum("linked")), (1, 1));
    let again = b.submit(&new, &links).await;
    assert_eq!(
        (&again["created"], &again["linked"]),
        (&json!(0), &json!(0))
    );
    assert!(link_error(&again).contains("Already imported"));

    assert_eq!(b.transactions().await.len(), 2);
    assert_eq!(b.links().len(), 2);
}

/// The bank row was imported once and that copy trashed; then the row is linked
/// to the user's own transaction. Restoring the copy would count it twice (#58).
#[tokio::test]
async fn test_linking_a_reoffered_row_blocks_restoring_the_trashed_import() {
    let b = Bank::new("l9").await;
    let data = b.submit(&[("t", "-5.00", DAY)], &[]).await;
    let imported = data["transactions"][0]["id"].as_str().unwrap().to_string();
    let path = format!("/api/v1/transactions/{imported}");
    assert_status(&delete_authenticated(&b.server, &path, &b.token).await, 200);

    let existing = b.add(b.account.id, "By hand", "-5.00", DAY).await;
    assert_eq!(b.submit(&[], &[("t", existing)]).await["linked"], 1);
    assert_eq!(b.links(), [("t".to_string(), Some(existing))]);

    let resp =
        post_authenticated(&b.server, &format!("{path}/restore"), &b.token, &json!({})).await;
    assert_status(&resp, 409);
}
