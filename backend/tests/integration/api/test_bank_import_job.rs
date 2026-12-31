//! Bank imports as a background job (#57).
//!
//! Tests cover:
//! - POST /api/v1/bank-providers/sync/:job_id/imports: what is refused before a job exists
//! - the job itself: created, linked, skipped and failed rows, transfers, progress, and
//!   an import that stops halfway
//! - POST /api/v1/bank-providers/imports/:job_id/retry: only the rows that did not go through
//! - POST /api/v1/bank-providers/sync/:job_id/import (no job): long titles are cut at a
//!   character (#307)

use super::test_bank_links::{Bank, DAY};
use super::v2_helpers::{create_account, create_category, new_user};
use crate::common::*;
use axum_test::TestResponse;
use diesel::prelude::*;
use master_of_coin_backend::{
    models::{
        BackgroundJob,
        bank_import::{BankImportInput, BankImportReport, StartBankImportResponse},
    },
    repositories::background_job::BackgroundJobRepository,
    schema::{background_jobs, bank_providers},
    services::bank_import_service,
    types::{JobStatus, JobType},
};
use serde_json::{Value, json};
use std::cell::RefCell;
use uuid::Uuid;

pub(super) fn row(id: &str, title: &str, amount: &str) -> Value {
    json!({ "external_transaction_id": id, "title": title, "amount": amount, "date": DAY })
}

fn id_of(v: &Value) -> Uuid {
    v["id"].as_str().unwrap().parse().unwrap()
}

/// (external id, status, error) of every item, in order.
fn outcomes(result: &Value) -> Vec<(&str, &str, &str)> {
    result["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["external_transaction_id"].as_str().unwrap(),
                i["status"].as_str().unwrap(),
                i["error"].as_str().unwrap_or(""),
            )
        })
        .collect()
}

impl Bank {
    async fn post_import(&self, sync_job: Uuid, body: Value) -> TestResponse {
        let path = format!("/api/v1/bank-providers/sync/{sync_job}/imports");
        post_authenticated(&self.server, &path, &self.token, &body).await
    }

    /// Queue an import and return its job id.
    pub async fn queue(&self, sync_job: Uuid, rows: Vec<Value>, links: &[(&str, Uuid)]) -> Uuid {
        let links: Vec<Value> = links
            .iter()
            .map(|(id, txn)| json!({ "external_transaction_id": id, "transaction_id": txn }))
            .collect();
        let total = rows.len() + links.len();
        let body = json!({ "transactions": rows, "links": links });
        let resp = self.post_import(sync_job, body).await;
        assert_status(&resp, 202);
        let started: StartBankImportResponse = extract_json(resp);
        assert_eq!(started.status, JobStatus::Pending);
        assert_eq!(started.total_items, total);
        started.job_id
    }

    async fn post_retry(&self, job_id: Uuid) -> TestResponse {
        let path = format!("/api/v1/bank-providers/imports/{job_id}/retry");
        post_authenticated(&self.server, &path, &self.token, &json!({})).await
    }

    /// Do what the worker does with a queued job, then read it back through the API.
    pub async fn work(&self, job_id: Uuid) -> Value {
        let pool = get_test_db_pool();
        let job = BackgroundJobRepository::update_running(&pool, job_id).unwrap();
        match bank_import_service::run_job(&pool, None, job.id, job.user_id, job.input).await {
            Ok(result) => BackgroundJobRepository::update_completed(&pool, job_id, result),
            Err(error) => BackgroundJobRepository::update_failed(&pool, job_id, &error),
        }
        .unwrap();
        self.get(&format!("/api/v1/jobs/{job_id}")).await
    }

    fn import_jobs(&self) -> Vec<BackgroundJob> {
        BackgroundJobRepository::find_by_user_and_type(
            &get_test_db_pool(),
            self.user_id,
            JobType::BankImport,
        )
        .unwrap()
    }
}

#[tokio::test]
async fn test_import_job_creates_links_and_reports_every_row() {
    let b = Bank::new("bi1").await;
    let mine = b.add(b.account.id, "Groceries", "-42.10", DAY).await;
    let sync = b.job(&[("new", "-9.99", DAY), ("have", "-42.10", DAY)]);
    let category = id_of(&create_category(&b.server, &b.token, "Fun").await);
    let mut netflix = row("new", "Netflix", "-9.99");
    netflix["category_id"] = json!(category);
    netflix["notes"] = json!("monthly");

    let job_id = b.queue(sync, vec![netflix], &[("have", mine)]).await;
    assert_eq!(
        b.transactions().await.len(),
        1,
        "nothing before the job runs"
    );
    let job = b.work(job_id).await;

    assert_eq!(job["status"], "COMPLETED");
    assert_eq!(job["job_type"], "BANK_IMPORT");
    assert_eq!(
        job["summary"],
        json!({ "total": 2, "processed": 2, "created": 1, "transfers": 0, "linked": 1, "skipped": 0, "failed": 0 })
    );
    assert_eq!(job["input"]["sync_job_id"], json!(sync));
    let items = job["result"]["items"].as_array().unwrap();
    assert_eq!(
        items[0],
        json!({ "external_transaction_id": "have", "status": "linked", "title": "Groceries",
                "amount": "-42.10", "date": DAY, "transaction_id": mine })
    );
    assert_eq!(items[1]["title"], "Netflix");
    assert_eq!(items[1]["amount"], "-9.99");

    let created: Uuid = items[1]["transaction_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let saved = b.get(&format!("/api/v1/transactions/{created}")).await;
    assert_eq!(saved["title"], "Netflix");
    assert_eq!(saved["amount"], "-9.99");
    assert_eq!(saved["category_id"], json!(category));
    assert_eq!(saved["notes"], "monthly");
    assert_eq!(
        b.links(),
        [
            ("have".to_string(), Some(mine)),
            ("new".to_string(), Some(created))
        ]
    );

    let listed = b.get("/api/v1/jobs?job_type=BANK_IMPORT").await;
    assert_eq!(listed[0]["summary"]["created"], 1);
}

#[tokio::test]
async fn test_import_job_skips_rows_that_are_already_imported() {
    let b = Bank::new("bi2").await;
    let sync = b.job(&[("a", "-1.00", DAY), ("b", "-2.00", DAY)]);
    // Submitted twice before either ran, and once with the same row in it twice.
    let first = b.queue(sync, vec![row("a", "A", "-1.00")], &[]).await;
    let rows = vec![
        row("a", "A", "-1.00"),
        row("b", "B", "-2.00"),
        row("b", "B", "-2.00"),
    ];
    let second = b.queue(sync, rows, &[]).await;
    b.work(first).await;
    let job = b.work(second).await;

    assert_eq!(job["status"], "COMPLETED");
    assert_eq!(
        outcomes(&job["result"]),
        [
            ("a", "skipped", ""),
            ("b", "created", ""),
            ("b", "skipped", "")
        ]
    );
    assert_eq!(b.transactions().await.len(), 2);
}

#[tokio::test]
async fn test_one_bad_row_fails_alone_and_retry_sends_only_that_one() {
    let b = Bank::new("bi3").await;
    let savings = id_of(&create_account(&b.server, &b.token, "Savings", "SAVINGS", "USD").await);
    let there = b.add(savings, "Arrived", "25.00", DAY).await;
    let elsewhere = b.add(savings, "Elsewhere", "-7.00", DAY).await;
    let category = id_of(&create_category(&b.server, &b.token, "Going").await);
    let ids = ["ok", "cat", "move", "taken", "link"];
    let sync = b.job(&ids.map(|id| (id, "-25.00", DAY)));

    let mut cat = row("cat", "Lost category", "-25.00");
    cat["category_id"] = json!(category);
    let transfer = json!({ "account_id": savings, "counterpart_transaction_id": there });
    let mut moved = row("move", "To savings", "-25.00");
    moved["transfer"] = transfer.clone();
    let mut taken = row("taken", "To savings again", "-25.00");
    taken["transfer"] = transfer;
    let rows = vec![row("ok", "Fine", "-25.00"), cat, moved, taken];
    let job_id = b.queue(sync, rows, &[("link", elsewhere)]).await;

    // Still queued: nothing to retry yet.
    assert_status(&b.post_retry(job_id).await, 400);
    let path = format!("/api/v1/categories/{category}");
    assert_success(&delete_authenticated(&b.server, &path, &b.token).await);

    let job = b.work(job_id).await;
    assert_eq!(job["status"], "COMPLETED");
    let got = outcomes(&job["result"]);
    assert_eq!(
        got[..4],
        [
            (
                "link",
                "failed",
                "The transaction to link to is on another account."
            ),
            ("ok", "created", ""),
            (
                "cat",
                "failed",
                "Its category or the other account no longer exists."
            ),
            ("move", "created", ""),
        ]
    );
    assert_eq!((got[4].0, got[4].1), ("taken", "failed"));
    assert!(
        !got[4].2.is_empty() && !got[4].2.starts_with("To savings again"),
        "a reason without the title: {}",
        got[4].2
    );
    assert_eq!(job["summary"]["transfers"], 1);
    assert_eq!(b.transactions().await.len(), 2, "failed rows leave nothing");

    let resp = b.post_retry(job_id).await;
    assert_status(&resp, 202);
    let again: StartBankImportResponse = extract_json(resp);
    assert_eq!(again.total_items, 3);
    let job = b.work(again.job_id).await;
    assert_eq!(job["previous_job_id"], json!(job_id));
    assert_eq!(job["summary"]["failed"], 3);
    assert_eq!(b.transactions().await.len(), 2);
}

#[tokio::test]
async fn test_nothing_to_retry_when_every_row_went_through() {
    let b = Bank::new("bi4").await;
    let sync = b.job(&[("a", "-1.00", DAY)]);
    let job_id = b.queue(sync, vec![row("a", "A", "-1.00")], &[]).await;
    b.work(job_id).await;
    let resp = b.post_retry(job_id).await;
    assert_status(&resp, 400);
    assert_eq!(b.import_jobs().len(), 1);

    let stranger = new_user(&b.server, "bi4other").await;
    let path = format!("/api/v1/bank-providers/imports/{job_id}/retry");
    let resp = post_authenticated(&b.server, &path, stranger.token(), &json!({})).await;
    assert_status(&resp, 404);
}

#[tokio::test]
async fn test_import_that_stops_halfway_keeps_its_progress_and_retries_the_rest() {
    let b = Bank::new("bi5").await;
    let ids: Vec<String> = (0..120).map(|i| format!("r{i:03}")).collect();
    let fetched: Vec<(&str, &str, &str)> = ids.iter().map(|i| (i.as_str(), "-1.00", DAY)).collect();
    let sync = b.job(&fetched);
    let rows = ids.iter().map(|i| row(i, i, "-1.00")).collect();
    let job_id = b.queue(sync, rows, &[]).await;

    let pool = get_test_db_pool();
    let job = BackgroundJobRepository::update_running(&pool, job_id).unwrap();
    let input: BankImportInput = serde_json::from_value(job.input.unwrap()).unwrap();
    let seen = RefCell::new(Vec::new());
    // The connection goes away after the first batch.
    let stopped = bank_import_service::import(&pool, None, b.user_id, input, |report| {
        seen.borrow_mut().push(report.summary.processed);
        let saved = serde_json::to_value(report).unwrap();
        BackgroundJobRepository::update_progress(&pool, job_id, saved).unwrap();
        if report.summary.processed == 50 {
            diesel::delete(bank_providers::table.find(b.provider_id))
                .execute(&mut pool.get().unwrap())
                .unwrap();
        }
    })
    .await;
    assert!(stopped.is_err());
    assert_eq!(*seen.borrow(), [0, 50], "progress is saved per batch");

    let running = b.get(&format!("/api/v1/jobs/{job_id}")).await;
    assert_eq!(running["status"], "RUNNING");
    assert_eq!(running["summary"]["total"], 120);
    assert_eq!(running["summary"]["processed"], 50);

    BackgroundJobRepository::update_failed(&pool, job_id, "stopped").unwrap();
    // Too late to count: the job is over.
    BackgroundJobRepository::update_progress(&pool, job_id, json!({})).unwrap();
    let failed = b.get(&format!("/api/v1/jobs/{job_id}")).await;
    assert_eq!(failed["summary"]["created"], 50);
    assert_eq!(failed["error"], "stopped");

    let resp = b.post_retry(job_id).await;
    assert_status(&resp, 202);
    let again: StartBankImportResponse = extract_json(resp);
    assert_eq!(again.total_items, 70);
    let job = b.work(again.job_id).await;
    assert_eq!(job["status"], "FAILED");
    assert_eq!(job["error"], "The bank connection was removed.");
}

#[tokio::test]
async fn test_import_saves_progress_while_it_runs() {
    let b = Bank::new("bi6").await;
    let ids: Vec<String> = (0..60).map(|i| format!("p{i:03}")).collect();
    let fetched: Vec<(&str, &str, &str)> = ids.iter().map(|i| (i.as_str(), "-1.00", DAY)).collect();
    let sync = b.job(&fetched);
    let rows = ids.iter().map(|i| row(i, i, "-1.00")).collect();
    let job_id = b.queue(sync, rows, &[]).await;

    // run_job alone, without the worker marking the job completed.
    let pool = get_test_db_pool();
    let job = BackgroundJobRepository::update_running(&pool, job_id).unwrap();
    bank_import_service::run_job(&pool, None, job_id, b.user_id, job.input)
        .await
        .unwrap();
    let saved = BackgroundJobRepository::find_by_id(&pool, job_id)
        .unwrap()
        .unwrap();
    let report: BankImportReport = serde_json::from_value(saved.result.unwrap()).unwrap();
    assert_eq!((report.summary.processed, report.items.len()), (60, 60));
    BackgroundJobRepository::update_failed(&pool, job_id, "test over").unwrap();
}

#[tokio::test]
async fn test_import_is_refused_before_a_job_exists() {
    let b = Bank::new("bi7").await;
    let sync = b.job(&[("a", "-1.00", DAY)]);
    let refuse = async |job: Uuid, body: Value, status: u16| {
        let resp = b.post_import(job, body).await;
        assert_status(&resp, status);
        extract_json::<Value>(resp)["error"]
            .as_str()
            .unwrap()
            .to_string()
    };

    refuse(sync, json!({}), 422).await;
    let unknown = json!({ "transactions": [row("zz", "A", "-1.00")] });
    assert!(refuse(sync, unknown, 422).await.contains("zz"));
    let link =
        json!({ "links": [{ "external_transaction_id": "zz", "transaction_id": Uuid::new_v4() }] });
    refuse(sync, link, 422).await;
    let untitled = json!({ "transactions": [row("a", "", "-1.00")] });
    assert!(refuse(sync, untitled, 422).await.contains("Title"));
    let good = json!({ "transactions": [row("a", "A", "-1.00")] });
    refuse(Uuid::new_v4(), good.clone(), 404).await;

    let stranger = new_user(&b.server, "bi7other").await;
    let theirs = id_of(&create_category(&b.server, stranger.token(), "Theirs").await);
    let mut stolen = row("a", "A", "-1.00");
    stolen["category_id"] = json!(theirs);
    refuse(sync, json!({ "transactions": [stolen] }), 401).await;
    let path = format!("/api/v1/bank-providers/sync/{sync}/imports");
    let resp = post_authenticated(&b.server, &path, stranger.token(), &good).await;
    assert_status(&resp, 404);

    diesel::update(background_jobs::table.find(sync))
        .set(background_jobs::status.eq(JobStatus::Running))
        .execute(&mut get_test_db_pool().get().unwrap())
        .unwrap();
    refuse(sync, good, 400).await;
    BackgroundJobRepository::update_failed(&get_test_db_pool(), sync, "test over").unwrap();

    assert!(b.import_jobs().is_empty());
}

#[tokio::test]
async fn test_import_from_the_web_app_needs_no_confirmation() {
    let b = Bank::new("bi8").await;
    let sync = b.job(&[("a", "-1.00", DAY)]);
    let resp = b
        .server
        .post(&format!("/api/v1/bank-providers/sync/{sync}/imports"))
        .add_header("Authorization", format!("Bearer {}", b.token))
        .add_header("X-External-Writes", "ask")
        .json(&json!({ "transactions": [row("a", "A", "-1.00")] }))
        .await;
    assert_status(&resp, 202);
    assert_eq!(b.import_jobs().len(), 1, "the rehearsal queued nothing");
}

#[tokio::test]
async fn test_a_bank_import_cannot_be_scheduled() {
    let b = Bank::new("bi9").await;
    let body = json!({ "name": "Nightly", "job_type": "BANK_IMPORT", "cron_expr": "0 2 * * *" });
    let resp = post_authenticated(&b.server, "/api/v1/schedules", &b.token, &body).await;
    assert_status(&resp, 400);
    let error = extract_json::<Value>(resp)["error"].to_string();
    assert!(error.contains("review"), "{error}");
}

#[tokio::test]
async fn test_direct_import_cuts_a_long_title_at_a_character() {
    let b = Bank::new("bi307").await;
    // (id, merchant, description, saved title). In the cut titles, byte 255 falls
    // inside a character.
    let cases = [
        ("accents", None, "é".repeat(300), "é".repeat(255)),
        ("emoji", None, "💶".repeat(300), "💶".repeat(255)),
        (
            "merchant",
            Some("Café"),
            "ü".repeat(300),
            format!("Café - {}", "ü".repeat(248)),
        ),
        ("plain", None, "x".repeat(300), "x".repeat(255)),
        // More than 255 bytes, but it fits.
        ("fits", None, "é".repeat(255), "é".repeat(255)),
    ];
    let rows = cases
        .iter()
        .map(|(id, merchant, description, _)| {
            json!({
                "external_id": id, "description": description, "amount": "-1.00",
                "currency": "USD", "date": DAY, "transaction_type": "DEBIT",
                "merchant_name": merchant, "category": null, "already_imported": false,
            })
        })
        .collect();
    let sync = b.job_with(rows);

    let path = format!("/api/v1/bank-providers/sync/{sync}/import");
    let body = json!({ "transaction_ids": cases.each_ref().map(|c| c.0) });
    let resp = post_authenticated(&b.server, &path, &b.token, &body).await;
    assert_status(&resp, 200);
    let result: Value = extract_json(resp);
    assert_eq!(
        result,
        json!({ "imported_count": 5, "skipped_count": 0, "errors": [] })
    );

    let links = b.links();
    let saved = b.transactions().await;
    for (id, _, _, title) in &cases {
        let (_, txn) = links.iter().find(|(ext, _)| ext == id).unwrap();
        let txn = saved.iter().find(|t| t["id"] == json!(txn)).unwrap();
        assert_eq!(txn["title"], json!(title), "{id}");
    }
}
