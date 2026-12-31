//! Splits on imported rows (#367): `splits` and `split_group_id` on a row of a bank
//! import or of POST /transactions/bulk-create.
//!
//! The rows follow the rules of `POST /transactions`, and their splits reach the provider
//! only as confirmed.

use super::external_writes::*;
use super::*;
use crate::test_bank_links::connect;
use http::Method;
use master_of_coin_backend::models::NewBackgroundJob;
use master_of_coin_backend::models::bulk_sync::{BulkSyncReport, BulkSyncRequest};
use master_of_coin_backend::repositories::background_job::BackgroundJobRepository;
use master_of_coin_backend::schema::{background_jobs, people};
use master_of_coin_backend::services::bank_import_service;
use master_of_coin_backend::services::bulk_sync_service::{MISMATCH_KEPT, run_bulk_sync};
use master_of_coin_backend::services::external_writes::ConfirmedWrites;
use master_of_coin_backend::services::external_writes::guard::GuardedProvider;
use master_of_coin_backend::types::{JobStatus, JobType};
use serde_json::Value;

/// A row of either import. The bank's id is ignored by the file import.
fn row(title: &str, amount: &str) -> Value {
    json!({
        "account_id": Uuid::nil(), "external_transaction_id": title,
        "title": title, "amount": amount, "date": DATE,
    })
}

fn split(fx: &GroupFixture, title: &str, amount: &str, shares: &[&str]) -> Value {
    let mut row = row(title, amount);
    row["splits"] = splits(fx, shares);
    row
}

fn file_import(fx: &GroupFixture, rows: &[Value]) -> Call {
    call(
        Method::POST,
        "/transactions/bulk-create",
        json!({ "account_id": fx.account_id, "transactions": rows }),
    )
}

/// A finished bank sync that returned a row for each of these titles.
pub(super) async fn bank_sync(fx: &GroupFixture, titles: &[&str]) -> Uuid {
    let provider = connect(fx.user_id, fx.account_id).await;
    let transactions: Vec<Value> = titles
        .iter()
        .map(|title| {
            json!({
                "external_id": title, "description": title, "amount": "-1.00", "currency": "EUR",
                "date": DATE, "transaction_type": "DEBIT", "merchant_name": null,
                "category": null, "already_imported": false,
            })
        })
        .collect();
    let job = BackgroundJobRepository::create_job(
        &fx.pool,
        NewBackgroundJob {
            user_id: fx.user_id,
            job_type: JobType::BankSync,
            status: JobStatus::Pending,
            previous_job_id: None,
            input: None,
        },
    )
    .unwrap();
    let total = titles.len();
    let result = json!({
        "provider_type": "TRUELAYER", "account_name": "ext-1", "bank_provider_id": provider,
        "account_id": fx.account_id, "balance": null, "transactions": transactions,
        "summary": { "total_fetched": total, "already_imported": 0, "new_transactions": total },
    });
    BackgroundJobRepository::update_completed(&fx.pool, job.id, result).unwrap();
    job.id
}

fn bank_import(sync: Uuid, rows: &[Value]) -> Call {
    call(
        Method::POST,
        format!("/bank-providers/sync/{sync}/imports"),
        json!({ "transactions": rows }),
    )
}

/// Do what the worker does with the last queued bank import, and return its report.
pub(super) async fn work(fx: &GroupFixture) -> (Uuid, Value) {
    let (id, input) = background_jobs::table
        .filter(background_jobs::user_id.eq(fx.user_id))
        .filter(background_jobs::job_type.eq(JobType::BankImport))
        .order(background_jobs::created_at.desc())
        .select((background_jobs::id, background_jobs::input))
        .first::<(Uuid, Option<Value>)>(&mut fx.pool.get().unwrap())
        .unwrap();
    let report = bank_import_service::run_job(&fx.pool, Some(&fx.service), id, fx.user_id, input)
        .await
        .unwrap();
    BackgroundJobRepository::update_completed(&fx.pool, id, report.clone()).unwrap();
    (id, report)
}

/// (title, status, error or sync error) of every row, in order.
fn outcomes(report: &Value) -> Vec<(&str, &str, &str)> {
    report["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            let reason = i["error"].as_str().or(i["sync_error"].as_str());
            (
                i["title"].as_str().unwrap(),
                i["status"].as_str().unwrap(),
                reason.unwrap_or(""),
            )
        })
        .collect()
}

/// Run the last queued bulk sync the way the worker does, with its list of confirmed writes.
async fn run_queued_sync(fx: &GroupFixture) -> BulkSyncReport {
    let request: BulkSyncRequest = serde_json::from_value(last_job_input(fx).unwrap()).unwrap();
    let service = match request.confirmed_writes {
        Some(tokens) => {
            let confirmed = ConfirmedWrites::new(tokens);
            fx.service
                .with_wrapped_providers(|p| GuardedProvider::wrap(p, confirmed.clone()))
        }
        None => fx.service.clone(),
    };
    let keep = request.keep_mismatches;
    run_bulk_sync(&service, &fx.pool, fx.user_id, request.items, keep).await
}

pub(super) fn id_of(fx: &GroupFixture, title: &str) -> Uuid {
    transactions::table
        .filter(transactions::user_id.eq(fx.user_id))
        .filter(transactions::title.eq(title))
        .select(transactions::id)
        .first(&mut fx.pool.get().unwrap())
        .unwrap()
}

fn sorted(mut splits: Vec<(Uuid, BigDecimal)>) -> Vec<(Uuid, BigDecimal)> {
    splits.sort();
    splits
}

/// The dinner is owed to the user, the repayment is the friend settling up.
fn dinner_and_repayment(fx: &GroupFixture) -> [Value; 3] {
    [
        split(fx, "Dinner", "-30.00", &["10.00", "12.00"]),
        split(fx, "Paid back", "4.00", &["4.00"]),
        row("Rent", "-900.00"),
    ]
}

async fn assert_dinner_and_repayment(fx: &GroupFixture, api: &Api) {
    let [first, second] = [fx.person_ids[0], fx.person_ids[1]];
    assert_eq!(
        sorted(stored_splits(&fx.pool, id_of(fx, "Dinner"))),
        sorted(vec![(first, dec("10.00")), (second, dec("12.00"))])
    );
    assert_eq!(
        stored_splits(&fx.pool, id_of(fx, "Paid back")),
        [(first, dec("-4.00"))]
    );
    assert!(stored_splits(&fx.pool, id_of(fx, "Rent")).is_empty());
    for (person, net) in [(first, "6.00"), (second, "12.00")] {
        let path = format!("/people/{person}");
        let resp = api.send(&call(Method::GET, path, json!(null)), None).await;
        let debts = extract_json::<Value>(resp)["debts"].clone();
        assert_eq!(debts.as_array().unwrap().len(), 1, "{debts}");
        assert_eq!(debts[0]["currency"], "EUR");
        assert_eq!(dec(debts[0]["net"].as_str().unwrap()), dec(net), "{debts}");
    }
}

#[tokio::test]
async fn test_a_file_import_saves_the_splits_and_moves_the_balances() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let resp = api
        .send(&file_import(&fx, &dinner_and_repayment(&fx)), None)
        .await;
    assert_status(&resp, 200);
    let data = extract_json::<Value>(resp)["data"].clone();
    assert_eq!(data["created"], 3);
    assert_eq!(
        data["transactions"][0]["splits"].as_array().unwrap().len(),
        2
    );
    assert_dinner_and_repayment(&fx, &api).await;

    // Sent by a job, so a whole statement does not keep the caller waiting.
    assert_eq!(sent(&fx.stub), [0; 4]);
    assert!(data["split_sync_job_id"].is_string(), "{data}");
    let report = run_queued_sync(&fx).await;
    assert_eq!((report.summary.total, report.summary.failed), (2, 0));
    assert_eq!(fx.stub.created_count(), 2);
}

#[tokio::test]
async fn test_a_bank_import_saves_the_splits_and_moves_the_balances() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let sync = bank_sync(&fx, &["Dinner", "Paid back", "Rent"]).await;
    let import = bank_import(sync, &dinner_and_repayment(&fx));
    assert_status(&api.send(&import, None).await, 202);
    let (_, report) = work(&fx).await;
    assert_eq!(report["summary"]["created"], 3);
    assert_dinner_and_repayment(&fx, &api).await;
    assert_eq!(sent(&fx.stub), [2, 0, 0, 0]);
}

#[tokio::test]
async fn test_a_split_group_is_kept_on_an_imported_row() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let api = Api::new(&fx).await;
    let sync = bank_sync(&fx, &["Bank"]).await;
    let grouped = |title: &str| {
        let mut row = split(&fx, title, "-50.00", &["10.00"; 4]);
        row["split_group_id"] = json!(fx.group_id);
        row
    };
    assert_status(
        &api.send(&file_import(&fx, &[grouped("File")]), None).await,
        200,
    );
    assert_status(
        &api.send(&bank_import(sync, &[grouped("Bank")]), None).await,
        202,
    );
    work(&fx).await;
    for title in ["File", "Bank"] {
        let id = id_of(&fx, title);
        assert_eq!(stored_split_group_id(&fx.pool, id), Some(fx.group_id));
        assert_eq!(stored_splits(&fx.pool, id).len(), 4);
    }
}

/// Every split rule of the transaction form, on both imports: the row with the problem is
/// named, and nothing is saved.
#[tokio::test]
async fn test_a_row_that_breaks_a_split_rule_is_named_and_nothing_is_imported() {
    let fx = fixture();
    let stranger = fixture();
    let api = Api::new(&fx).await;
    let mine = fx.person_ids[0];
    let with = |splits: Value| {
        let mut row = row("Lunch", "-20.00");
        row["splits"] = splits;
        row
    };
    let (small_group, _) = fx.add_disjoint_group(1);
    let mut outsider = with(json!([{ "person_id": mine, "amount": "5.00" }]));
    outsider["split_group_id"] = json!(small_group);
    let mut transfer = with(json!([{ "person_id": mine, "amount": "5.00" }]));
    transfer["transfer"] = json!({ "account_id": fx.account_id });
    let mut their_group = with(json!([]));
    their_group["split_group_id"] = json!(stranger.group_id);
    let cases = [
        (
            422,
            "cannot exceed",
            split(&fx, "Lunch", "-20.00", &["15.00", "5.01"]),
        ),
        (
            422,
            "finer than a cent",
            split(&fx, "Lunch", "-20.00", &["5.001"]),
        ),
        (
            422,
            "Duplicate",
            with(json!([
                { "person_id": mine, "amount": "5.00" }, { "person_id": mine, "amount": "6.00" }
            ])),
        ),
        (422, "not members", outsider),
        (422, "both a transfer and a split", transfer),
        (
            401,
            "does not belong",
            with(json!([{ "person_id": stranger.person_ids[0], "amount": "5.00" }])),
        ),
        (403, "does not belong", their_group),
    ];
    let sync = bank_sync(&fx, &["Fine", "Lunch"]).await;
    for (status, reason, bad) in cases {
        let rows = [split(&fx, "Fine", "-10.00", &["5.00"]), bad];
        for import in [file_import(&fx, &rows), bank_import(sync, &rows)] {
            let resp = api.send(&import, None).await;
            assert_status(&resp, status);
            let error = extract_json::<Value>(resp)["error"]
                .as_str()
                .unwrap()
                .to_string();
            assert!(error.contains(reason), "{reason}: {error}");
            assert!(status == 403 || error.starts_with("Lunch: "), "{error}");
        }
    }
    assert!(titles(&fx).is_empty());
    assert!(last_job_input(&fx).is_none(), "no import was queued");
}

/// #114 for a whole batch: one list with every entry, and only those are sent.
#[tokio::test]
async fn test_a_file_import_lists_its_provider_entries_first() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    // The same coffee twice: two entries, not one that both rows share.
    let coffee = || split(&fx, "Coffee", "-6.00", &["3.00"]);
    let import = file_import(&fx, &[coffee(), coffee(), row("Rent", "-900.00")]);

    let (writes, confirm) = api.ask(&import).await;
    let summaries: Vec<&Value> = writes.iter().map(|w| &w["summary"]).collect();
    assert_eq!(summaries, ["Add “Coffee” to Splitwise"; 2]);
    assert!(titles(&fx).is_empty(), "asking saves nothing");
    assert!(last_job_input(&fx).is_none(), "asking queues nothing");
    assert_eq!(sent(&fx.stub), [0; 4]);

    assert_status(&api.send(&import, Some(&confirm)).await, 200);
    assert_eq!(titles(&fx).len(), 3);
    let report = run_queued_sync(&fx).await;
    assert_eq!(report.summary.failed, 0, "{:?}", report.items);
    assert_eq!(sent(&fx.stub), [2, 0, 0, 0]);
}

#[tokio::test]
async fn test_a_bank_import_lists_its_provider_entries_first() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let titles_in = ["Dinner", "Taxi", "Rent"];
    let sync = bank_sync(&fx, &titles_in).await;
    let rows = [
        split(&fx, "Dinner", "-30.00", &["10.00", "12.00"]),
        split(&fx, "Taxi", "-14.00", &["7.00"]),
        row("Rent", "-900.00"),
    ];
    let import = bank_import(sync, &rows);

    let (writes, confirm) = api.ask(&import).await;
    let summaries: Vec<&Value> = writes.iter().map(|w| &w["summary"]).collect();
    assert_eq!(
        summaries,
        ["Add “Dinner” to Splitwise", "Add “Taxi” to Splitwise"]
    );
    assert!(titles(&fx).is_empty(), "asking saves nothing");

    // With one of the two confirmed, the other is imported, not sent, and says so.
    let first = confirm.split(',').next().unwrap();
    assert_status(&api.send(&import, Some(first)).await, 202);
    let (_, report) = work(&fx).await;
    assert_eq!(report["summary"]["created"], 3);
    assert_eq!(report["summary"]["failed"], 0);
    let got = outcomes(&report);
    assert_eq!(got[0], ("Dinner", "created", ""));
    assert_eq!((got[1].0, got[1].1), ("Taxi", "created"));
    assert!(!got[1].2.is_empty());
    assert_eq!(got[2], ("Rent", "created", ""));
    assert_eq!(sent(&fx.stub), [1, 0, 0, 0]);
}

/// An entry like it is already there with other shares: nobody overwrites it unasked.
#[tokio::test]
async fn test_an_import_leaves_a_different_provider_entry_alone() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let already_there = |amount: &str| {
        let person = |id: &str, paid: &str, owed: &str| {
            json!({ "external_user_id": id, "first_name": "Group", "last_name": "Member",
                    "paid_share": paid, "owed_share": owed })
        };
        let users = json!([
            person(&fx.payer_external_id, amount, "1.00"),
            person(&fx.member_external_ids[0], "0.00", "1.00"),
        ]);
        let mut expense = external_expense(&format!("there-{}", Uuid::new_v4().simple()), users);
        expense.cost = amount.to_string();
        fx.stub.seed_expense(expense);
    };
    already_there("30.00");
    already_there("40.00");
    let sync = bank_sync(&fx, &["Bank dinner"]).await;
    let bank = bank_import(sync, &[split(&fx, "Bank dinner", "-30.00", &["10.00"])]);
    let file = file_import(&fx, &[split(&fx, "File dinner", "-40.00", &["10.00"])]);

    assert_status(&api.send(&bank, Some("ask")).await, 202);
    let (_, report) = work(&fx).await;
    assert_eq!(
        outcomes(&report),
        [("Bank dinner", "created", MISMATCH_KEPT)]
    );

    assert_status(&api.send(&file, Some("ask")).await, 200);
    let report = run_queued_sync(&fx).await;
    assert_eq!(report.items[0].error.as_deref(), Some(MISMATCH_KEPT));
    assert_eq!(sent(&fx.stub), [0; 4]);

    // Trying again must not turn into an overwrite either.
    let job = background_jobs::table
        .filter(background_jobs::user_id.eq(fx.user_id))
        .filter(background_jobs::job_type.eq(JobType::BulkSync))
        .select(background_jobs::id)
        .first::<Uuid>(&mut fx.pool.get().unwrap())
        .unwrap();
    BackgroundJobRepository::update_completed(&fx.pool, job, json!(report)).unwrap();
    let retry = call(Method::POST, format!("/sync/{job}/retry"), json!(null));
    assert_status(&api.send(&retry, Some("ask")).await, 202);
    assert_eq!(last_job_input(&fx).unwrap()["keep_mismatches"], true);
}

#[tokio::test]
async fn test_a_failed_row_keeps_the_splits_of_the_others() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let [first, second] = [fx.person_ids[0], fx.person_ids[1]];
    let sync = bank_sync(&fx, &["Good", "Gone", "Also good"]).await;
    let mut gone = row("Gone", "-20.00");
    gone["splits"] = json!([{ "person_id": second, "amount": "9.00" }]);
    let rows = [
        split(&fx, "Good", "-10.00", &["5.00"]),
        gone,
        split(&fx, "Also good", "-12.00", &["6.00"]),
    ];
    assert_status(&api.send(&bank_import(sync, &rows), None).await, 202);
    // Removed after the review, before the worker got to it.
    diesel::delete(people::table.find(second))
        .execute(&mut fx.pool.get().unwrap())
        .unwrap();

    let (job, report) = work(&fx).await;
    assert_eq!(
        outcomes(&report),
        [
            ("Good", "created", ""),
            (
                "Gone",
                "failed",
                "Its category, or someone it is split with, no longer exists."
            ),
            ("Also good", "created", ""),
        ]
    );
    for (title, share) in [("Good", "5.00"), ("Also good", "6.00")] {
        assert_eq!(
            stored_splits(&fx.pool, id_of(&fx, title)),
            [(first, dec(share))]
        );
    }
    assert_eq!(titles(&fx).len(), 2, "the failed row leaves nothing");

    // The retry still carries the split of the row that failed.
    let retry = call(
        Method::POST,
        format!("/bank-providers/imports/{job}/retry"),
        json!(null),
    );
    assert_status(&api.send(&retry, None).await, 202);
    let left = last_job_input(&fx).unwrap()["transactions"].clone();
    assert_eq!(left.as_array().unwrap().len(), 1);
    assert_eq!(left[0]["splits"][0]["amount"], "9.00");
}

#[tokio::test]
async fn test_rows_without_a_linked_person_ask_and_send_nothing() {
    let fx = setup_group_fixture(GroupFixtureOptions {
        member_count: 1,
        unmapped_members: vec![0],
        ..Default::default()
    });
    let api = Api::new(&fx).await;
    let sync = bank_sync(&fx, &["Bank"]).await;
    let bank = bank_import(sync, &[split(&fx, "Bank", "-10.00", &["5.00"])]);
    assert_status(&api.send(&bank, Some("ask")).await, 202);
    assert_eq!(outcomes(&work(&fx).await.1), [("Bank", "created", "")]);

    let rows = [
        split(&fx, "File", "-11.00", &["5.00"]),
        row("Plain", "-1.00"),
    ];
    let resp = api.send(&file_import(&fx, &rows), Some("ask")).await;
    assert_status(&resp, 200);
    let data = extract_json::<Value>(resp)["data"].clone();
    assert_eq!(data["created"], 2);
    assert!(data.get("split_sync_job_id").is_none(), "{data}");
    assert_eq!(stored_splits(&fx.pool, id_of(&fx, "File")).len(), 1);
    assert_eq!(sent(&fx.stub), [0; 4]);
}
