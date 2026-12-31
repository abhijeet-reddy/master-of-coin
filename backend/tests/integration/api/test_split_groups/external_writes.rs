//! Confirming writes outside Master of Coin (#114, #299).
//!
//! `X-External-Writes: ask` must list exactly what the request then writes, and must save
//! and send nothing itself. The stub provider shows what was really sent.

use super::*;
use axum_test::{TestResponse, TestServer};
use http::{HeaderName, HeaderValue, Method};
use master_of_coin_backend::models::bulk_sync::BulkSyncRequest;
use master_of_coin_backend::schema::background_jobs;
use master_of_coin_backend::services::external_writes::ConfirmedWrites;
use master_of_coin_backend::services::external_writes::guard::GuardedProvider;
use serde_json::Value;
use std::path::Path;
use std::sync::LazyLock;

pub(super) const DATE: &str = "2026-12-01T12:00:00Z";

pub(super) struct Api {
    server: TestServer,
    token: String,
}

impl Api {
    pub(super) async fn new(fx: &GroupFixture) -> Self {
        Self::with_service(fx, fx.service.clone()).await
    }

    pub(super) async fn with_service(fx: &GroupFixture, service: SplitSyncService) -> Self {
        Self {
            server: create_test_server_with_split_sync(service).await,
            token: fixture_token(fx),
        }
    }

    pub(super) async fn send(&self, call: &Call, external_writes: Option<&str>) -> TestResponse {
        self.send_with(call, external_writes, None).await
    }

    pub(super) async fn send_with(
        &self,
        call: &Call,
        external_writes: Option<&str>,
        idempotency_key: Option<&str>,
    ) -> TestResponse {
        let bearer = HeaderValue::from_str(&format!("Bearer {}", self.token)).unwrap();
        let mut request = self
            .server
            .method(call.method.clone(), &format!("/api/v1{}", call.path))
            .add_header(http::header::AUTHORIZATION, bearer);
        if let Some(value) = external_writes {
            request = request.add_header(
                HeaderName::from_static("x-external-writes"),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        if let Some(key) = idempotency_key {
            request = request.add_header(
                HeaderName::from_static("idempotency-key"),
                HeaderValue::from_str(key).unwrap(),
            );
        }
        match &call.body {
            Some(body) => request.json(body).await,
            None => request.await,
        }
    }

    /// The list for `call`, and the header that confirms it.
    pub(super) async fn ask(&self, call: &Call) -> (Vec<Value>, String) {
        let response = self.send(call, Some("ask")).await;
        assert_status(&response, 428);
        let body: Value = extract_json(response);
        (
            body["writes"].as_array().unwrap().clone(),
            body["confirm_with"].as_str().unwrap().to_string(),
        )
    }
}

pub(super) struct Call {
    method: Method,
    path: String,
    body: Option<Value>,
}

pub(super) fn call(method: Method, path: impl Into<String>, body: Value) -> Call {
    Call {
        method,
        path: path.into(),
        body: (!body.is_null()).then_some(body),
    }
}

/// How many writes the stub received, by kind.
pub(super) fn sent(stub: &StubSplitProvider) -> [usize; 4] {
    [
        stub.created_count(),
        stub.updated_expense_ids().len(),
        stub.deleted_expense_ids().len(),
        stub.undeleted_expense_ids().len(),
    ]
}

pub(super) fn splits(fx: &GroupFixture, shares: &[&str]) -> Value {
    fx.person_ids
        .iter()
        .zip(shares)
        .map(|(person, amount)| json!({"person_id": person, "amount": amount}))
        .collect()
}

fn dinner(fx: &GroupFixture, amount: &str, shares: &[&str]) -> Value {
    json!({
        "account_id": fx.account_id,
        "category_id": fx.category_id,
        "title": "Dinner",
        "amount": amount,
        "date": DATE,
        "splits": splits(fx, shares),
        "split_links": if shares.is_empty() { json!([]) } else { NEW_ENTRY.clone() },
    })
}

/// What a client sends to have a split added on Splitwise (#365).
pub(super) static NEW_ENTRY: LazyLock<Value> =
    LazyLock::new(|| json!([{ "provider_type": "splitwise", "action": "create" }]));

fn owes(write: &Value) -> Vec<(String, Option<BigDecimal>, BigDecimal, Option<BigDecimal>)> {
    let number = |v: &Value| v.as_str().map(dec);
    write["people"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["name"].as_str().unwrap().to_string(),
                number(&p["owes_before"]),
                number(&p["owes_after"]).unwrap(),
                number(&p["change"]),
            )
        })
        .collect()
}

fn change<'a>(write: &'a Value, field: &str) -> Option<&'a Value> {
    write["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["field"] == field)
}

fn stored_amount(fx: &GroupFixture, transaction_id: Uuid) -> BigDecimal {
    transactions::table
        .find(transaction_id)
        .select(transactions::amount)
        .first(&mut fx.pool.get().unwrap())
        .unwrap()
}

/// In id order, because tests compare two reads and Postgres promises no order by itself.
pub(super) fn titles(fx: &GroupFixture) -> Vec<String> {
    transactions::table
        .filter(transactions::user_id.eq(fx.user_id))
        .order(transactions::id)
        .select(transactions::title)
        .load(&mut fx.pool.get().unwrap())
        .unwrap()
}

pub(super) fn last_job_input(fx: &GroupFixture) -> Option<Value> {
    background_jobs::table
        .filter(background_jobs::user_id.eq(fx.user_id))
        .order(background_jobs::created_at.desc())
        .select(background_jobs::input)
        .first::<Option<Value>>(&mut fx.pool.get().unwrap())
        .optional()
        .unwrap()
        .flatten()
}

/// Two mapped people, no split group.
pub(super) fn fixture() -> GroupFixture {
    setup_group_fixture(GroupFixtureOptions {
        member_count: 2,
        ..Default::default()
    })
}

async fn synced(fx: &GroupFixture, title: &str, amount: &str) -> (Uuid, String) {
    let id = fx.add_transaction_with_group(title, amount, DATE, None, &fx.person_ids);
    fx.service.send_split(id).await.unwrap();
    (id, fx.linked_expense_id(id).unwrap())
}

#[tokio::test]
async fn test_a_new_split_is_listed_then_created_once_confirmed() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let create = call(
        Method::POST,
        "/transactions",
        dinner(&fx, "-30.00", &["10.00", "12.00"]),
    );

    let (writes, confirm) = api.ask(&create).await;

    assert_eq!(writes.len(), 1, "{:?}", writes);
    assert_eq!(writes[0]["action"], "create");
    assert_eq!(writes[0]["summary"], "Add “Dinner” to Splitwise");
    assert_eq!(writes[0]["currency"], "EUR");
    assert_eq!(change(&writes[0], "total").unwrap()["after"], "30.00");
    let mut people = owes(&writes[0]);
    people.sort_by(|a, b| a.0.cmp(&b.0));
    let zero = || Some(dec("0"));
    assert_eq!(
        people,
        [
            (
                "Group Member 1".to_string(),
                zero(),
                dec("10.00"),
                Some(dec("10.00"))
            ),
            (
                "Group Member 2".to_string(),
                zero(),
                dec("12.00"),
                Some(dec("12.00"))
            ),
        ]
    );
    // An id made up for the rehearsal must not reach the client.
    assert!(writes[0].get("transaction_id").is_none());
    assert!(writes[0].get("expense_url").is_none());
    assert_eq!(titles(&fx), Vec::<String>::new(), "asking saves nothing");
    assert_eq!(sent(&fx.stub), [0; 4], "asking sends nothing");

    assert_status(&api.send(&create, Some(&confirm)).await, 201);
    assert_eq!(titles(&fx), ["Dinner"]);
    assert_eq!(sent(&fx.stub), [1, 0, 0, 0]);
}

/// The two paths the issue names: neither looks like a sync, and both reach the provider.
#[tokio::test]
async fn test_an_amount_change_and_an_unsplit_are_listed_with_what_people_owe() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let (id, expense) = synced(&fx, "Dinner", "-30.00").await;
    let path = format!("/transactions/{}", id);

    let edit = call(
        Method::PUT,
        path.clone(),
        json!({"amount": "-45.00", "splits": splits(&fx, &["15.00", "10.00"])}),
    );
    let (writes, _) = api.ask(&edit).await;
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["summary"], "Update “Dinner” on Splitwise");
    assert_eq!(writes[0]["transaction_id"], json!(id));
    assert_eq!(
        writes[0]["expense_url"],
        format!("https://www.splitwise.com/expenses/{}", expense)
    );
    assert_eq!(
        *change(&writes[0], "total").unwrap(),
        json!({"field": "total", "before": "30.00", "after": "45.00"})
    );
    let people = owes(&writes[0]);
    assert!(people.contains(&(
        "Group Member 1".to_string(),
        Some(dec("10")),
        dec("15"),
        Some(dec("5"))
    )));
    assert!(people.contains(&(
        "Group Member 2".to_string(),
        Some(dec("10")),
        dec("10"),
        Some(dec("0"))
    )));

    let unsplit = call(
        Method::PUT,
        path,
        json!({"splits": [], "split_group_id": null}),
    );
    let (writes, confirm) = api.ask(&unsplit).await;
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["action"], "delete");
    assert_eq!(writes[0]["summary"], "Delete “Dinner” from Splitwise");
    assert_eq!(owes(&writes[0])[0].3, Some(dec("-10")));
    assert_eq!(stored_amount(&fx, id), dec("-30.00"), "nothing was saved");
    assert_eq!(stored_splits(&fx.pool, id).len(), 2, "nothing was saved");
    assert_eq!(fx.stub.expense_ids(), [expense.clone()]);

    assert_status(&api.send(&unsplit, Some(&confirm)).await, 200);
    assert_eq!(fx.stub.deleted_expense_ids(), [expense]);
}

/// 30.00 USD becoming 30.00 EUR is a change (#343), and the two can't be subtracted.
#[tokio::test]
async fn test_a_change_of_currency_is_listed_with_both_currencies() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let (id, expense_id) = synced(&fx, "Dinner", "-30.00").await;
    let mut expense = fx.stub.expenses().remove(0);
    fx.stub.take_expense(&expense_id);
    expense.currency_code = "USD".to_string();
    fx.stub.seed_expense(expense);
    let push = call(
        Method::POST,
        format!("/transactions/{}/resolve-split-mismatch", id),
        json!({"external_expense_id": expense_id, "action": "push"}),
    );

    let (writes, confirm) = api.ask(&push).await;

    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0]["currency_before"], "USD");
    assert_eq!(writes[0]["currency"], "EUR");
    assert_eq!(
        writes[0]["changes"],
        json!([{"field": "total", "before": "30.00", "after": "30.00"}])
    );
    for (name, before, after, change) in owes(&writes[0]) {
        assert_eq!((before, after), (Some(dec("10")), dec("10")), "{}", name);
        assert_eq!(change, None, "{}", name);
    }
    assert_eq!(fx.stub.expenses()[0].currency_code, "USD", "not sent yet");

    assert_status(&api.send(&push, Some(&confirm)).await, 200);
    assert_eq!(fx.stub.expenses()[0].currency_code, "EUR");

    // Nothing left to change, so no second currency.
    let (writes, _) = api.ask(&push).await;
    assert!(writes[0].get("currency_before").is_none());
    assert_eq!(writes[0]["changes"], json!([]));
}

#[tokio::test]
async fn test_leaving_a_split_group_names_the_provider_group() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let api = Api::new(&fx).await;
    let id = fx.add_group_transaction("Massage", "-50.00", DATE);
    fx.service.send_split(id).await.unwrap();

    let (writes, confirm) = api
        .ask(&call(
            Method::PUT,
            format!("/transactions/{}", id),
            json!({"split_group_id": null}),
        ))
        .await;

    assert_eq!(
        *change(&writes[0], "group").unwrap(),
        json!({"field": "group", "before": "Thai Massaaaaa", "after": null})
    );
    assert!(confirm.starts_with("confirmed "));
}

/// Every endpoint that reaches a split provider: asking lists the writes and sends none,
/// and confirming sends exactly as many as were listed.
#[tokio::test]
async fn test_every_path_to_a_provider_is_listed_before_it_writes() {
    let fx = fixture();
    let api = Api::new(&fx).await;

    let (edited, _) = synced(&fx, "Edited", "-31.00").await;
    let (deleted, _) = synced(&fx, "Deleted", "-32.00").await;
    let (bulk_a, _) = synced(&fx, "Bulk A", "-33.00").await;
    let (bulk_b, _) = synced(&fx, "Bulk B", "-34.00").await;
    let (resolved, resolved_expense) = synced(&fx, "Resolved", "-35.00").await;
    let (retried, _) = synced(&fx, "Retried", "-36.00").await;
    let unsynced = fx.add_transaction_with_group("Unsynced", "-37.00", DATE, None, &fx.person_ids);
    fx.service.sync_transaction(unsynced).await.unwrap();
    choose_new_entry(unsynced);
    let retried_record =
        SplitSyncRecordRepository::find_by_transaction_id(&fx.pool, retried).unwrap()[0].id;
    // Its remote delete failed, so deleting it for good still owes one.
    let (forever, _) = synced(&fx, "Forever", "-38.00").await;
    fx.stub.fail_deletes(Some("down"));
    let trash = call(
        Method::DELETE,
        format!("/transactions/{}", forever),
        json!(null),
    );
    assert_status(&api.send(&trash, None).await, 200);
    fx.stub.fail_deletes(None);

    let tx = |id: Uuid| format!("/transactions/{}", id);
    let paid_by_other = json!({
        "category_id": fx.category_id,
        "title": "Paid by a friend",
        "amount": -20.0,
        "total_cost": 40.0,
        "currency": "EUR",
        "date": DATE,
        "payer_person_id": fx.person_ids[0],
        "split_links": NEW_ENTRY.clone(),
        "expense_participants": [
            {"name": "Group Member 1", "external_user_id": fx.member_external_ids[0],
             "paid_share": "40.00", "owed_share": "20.00"},
            {"name": "You", "external_user_id": fx.payer_external_id,
             "paid_share": "0.00", "owed_share": "20.00"},
        ],
    });
    let paths: Vec<(&str, usize, Call)> = vec![
        (
            "create",
            1,
            call(
                Method::POST,
                "/transactions",
                dinner(&fx, "-30.00", &["10.00", "10.00"]),
            ),
        ),
        (
            "paid by others",
            1,
            call(Method::POST, "/debt-transactions", paid_by_other),
        ),
        (
            "edit without new amounts",
            1,
            call(Method::PUT, tx(edited), json!({"title": "Renamed"})),
        ),
        ("delete", 1, call(Method::DELETE, tx(deleted), json!(null))),
        (
            "restore",
            1,
            call(Method::POST, tx(deleted) + "/restore", json!(null)),
        ),
        (
            "bulk delete",
            2,
            call(
                Method::POST,
                "/transactions/bulk-delete",
                json!({"ids": [bulk_a, bulk_b]}),
            ),
        ),
        (
            "delete forever",
            1,
            call(
                Method::DELETE,
                tx(forever) + "?is_permanent=true",
                json!(null),
            ),
        ),
        (
            "sync",
            1,
            call(Method::POST, tx(unsynced) + "/sync-split", json!(null)),
        ),
        (
            "retry",
            1,
            call(
                Method::POST,
                format!("/splits/{}/retry-sync", retried_record),
                json!(null),
            ),
        ),
        (
            "push a mismatch",
            1,
            call(
                Method::POST,
                tx(resolved) + "/resolve-split-mismatch",
                json!({"external_expense_id": resolved_expense, "action": "push"}),
            ),
        ),
    ];

    for (name, expected, request) in paths {
        let before = sent(&fx.stub);
        let transactions_before = titles(&fx);
        let (writes, confirm) = api.ask(&request).await;
        assert_eq!(writes.len(), expected, "{}: {:?}", name, writes);
        for write in &writes {
            assert_ne!(write["action"], "unknown", "{}: {:?}", name, write);
            assert!(!owes(write).is_empty(), "{}: {:?}", name, write);
            if write["action"] != "create" {
                assert!(write["transaction_id"].is_string(), "{}: {:?}", name, write);
            }
        }
        assert_eq!(sent(&fx.stub), before, "{}: asking sends nothing", name);
        assert_eq!(titles(&fx), transactions_before, "{}: nor saves", name);

        let response = api.send(&request, Some(&confirm)).await;
        assert_success(&response);
        let written: usize = sent(&fx.stub).iter().sum::<usize>() - before.iter().sum::<usize>();
        assert_eq!(written, expected, "{}: only what was listed", name);
    }
}

#[tokio::test]
async fn test_a_request_that_writes_nothing_elsewhere_is_not_held_up() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let mut unsplit = dinner(&fx, "-30.00", &[]);
    unsplit["title"] = json!("Alone");
    let create = call(Method::POST, "/transactions", unsplit);
    assert_status(&api.send(&create, Some("ask")).await, 201);
    assert_eq!(titles(&fx), ["Alone"], "saved once, by the real run");

    // Drift detection reads the provider and changes nothing.
    let drift = call(
        Method::POST,
        "/drift-detection",
        json!({"start_date": "2026-12-01T00:00:00Z", "end_date": "2026-12-02T00:00:00Z"}),
    );
    assert_status(&api.send(&drift, Some("ask")).await, 202);
}

#[tokio::test]
async fn test_a_refused_request_answers_with_the_refusal() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let too_much = call(
        Method::POST,
        "/transactions",
        dinner(&fx, "-30.00", &["20.00", "20.00"]),
    );
    let asked = api.send(&too_much, Some("ask")).await;
    let plain = api.send(&too_much, None).await;
    assert_eq!(asked.status_code(), plain.status_code());
    assert_eq!(asked.text(), plain.text());
    assert_eq!(sent(&fx.stub), [0; 4]);
}

/// The guard is what makes a silent write impossible: whatever the list missed is refused.
#[tokio::test]
async fn test_a_write_that_was_not_confirmed_is_refused_and_shown() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let (id, _) = synced(&fx, "Dinner", "-30.00").await;
    let before = sent(&fx.stub);
    let edit = |title: &str| {
        call(
            Method::PUT,
            format!("/transactions/{}", id),
            json!({"title": title}),
        )
    };
    let (_, confirm) = api.ask(&edit("Lunch")).await;

    // Confirmed for one title, sent with another.
    assert_status(&api.send(&edit("Breakfast"), Some(&confirm)).await, 200);

    assert_eq!(sent(&fx.stub), before, "nothing was sent");
    let records = SplitSyncRecordRepository::find_by_transaction_id(&fx.pool, id).unwrap();
    assert!(records.iter().all(|r| r.sync_status == "failed"));
    let reason = records[0].last_error.clone().unwrap();
    assert!(
        reason.contains("not on the list you confirmed"),
        "{}",
        reason
    );

    // The list that was confirmed still works, once.
    assert_status(&api.send(&edit("Lunch"), Some(&confirm)).await, 200);
    assert_eq!(fx.stub.expenses()[0].description, "Lunch");
}

#[tokio::test]
async fn test_requests_without_the_header_are_not_affected() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let create = call(
        Method::POST,
        "/transactions",
        dinner(&fx, "-30.00", &["10.00", "10.00"]),
    );
    assert_status(&api.send(&create, None).await, 201);
    assert_eq!(sent(&fx.stub), [1, 0, 0, 0]);

    assert_status(&api.send(&create, Some("yes")).await, 400);
    assert_eq!(titles(&fx).len(), 1, "a header we don't know saves nothing");
}

/// SplitPro cannot undelete, so a restore there is a new expense, and is listed as one.
#[tokio::test]
async fn test_a_restore_without_undelete_writes_nothing_to_confirm() {
    let fx = fixture();
    let (service, splitpro, _, nikil) = with_splitpro_nikil(&fx);
    let api = Api::with_service(&fx, service.clone()).await;
    let id = fx.add_transaction_with_group("Taxi", "-20.00", DATE, None, &[nikil]);
    service.send_split(id).await.unwrap();
    let path = format!("/transactions/{}", id);
    let trash = call(Method::DELETE, path.clone(), json!(null));
    assert_status(&api.send(&trash, None).await, 200);

    let restore = call(Method::POST, path + "/restore", json!(null));
    assert_status(&api.send(&restore, Some("ask")).await, 200);
    assert_eq!(splitpro.created_count(), 1);

    // It is asked about in Links to review instead, with why.
    let list = call(Method::GET, "/split-links", json!(null));
    let waiting: Vec<Value> = extract_json(api.send(&list, None).await);
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0]["title"], "Taxi");
    assert_eq!(
        waiting[0]["detail"],
        "The expense it was linked to was deleted there"
    );
}

/// Editing what a friend paid changes the expense details and the transaction. As one
/// request it is one list, and declining it keeps neither half.
#[tokio::test]
async fn test_expense_details_and_the_transaction_are_confirmed_together() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let shares = |cost: &str, friend: &str, you: &str| {
        json!([
            {"name": "Group Member 1", "external_user_id": fx.member_external_ids[0],
             "paid_share": cost, "owed_share": friend},
            {"name": "You", "external_user_id": fx.payer_external_id,
             "paid_share": "0.00", "owed_share": you},
        ])
    };
    let create = call(
        Method::POST,
        "/debt-transactions",
        json!({
            "title": "Tickets", "amount": -20.0, "total_cost": 40.0, "currency": "EUR",
            "date": DATE, "payer_person_id": fx.person_ids[0],
            "expense_participants": shares("40.00", "20.00", "20.00"),
            "split_links": NEW_ENTRY.clone(),
        }),
    );
    let created = api.send(&create, None).await;
    assert_status(&created, 201);
    let created: Value = extract_json(created);
    let id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    let edit = call(
        Method::PUT,
        format!("/transactions/{}", id),
        json!({
            "title": "Train tickets",
            "expense_details": {
                "total_cost": 50.0,
                "expense_participants": shares("50.00", "20.00", "30.00"),
            },
        }),
    );
    let (writes, confirm) = api.ask(&edit).await;
    assert_eq!(writes.len(), 1);
    assert_eq!(
        *change(&writes[0], "title").unwrap(),
        json!({"field": "title", "before": "Tickets", "after": "Train tickets"})
    );
    assert_eq!(change(&writes[0], "total").unwrap()["after"], "50.00");
    // The friend paid, so they are owed the user's share: 20 before, 30 after.
    assert_eq!(
        owes(&writes[0]),
        [(
            "Group Member 1".to_string(),
            Some(dec("-20")),
            dec("-30"),
            Some(dec("-10"))
        )]
    );
    assert_eq!(stored_amount(&fx, id), dec("-20"), "nothing was saved");

    assert_status(&api.send(&edit, Some(&confirm)).await, 200);
    assert_eq!(stored_amount(&fx, id), dec("-30"));
    assert_eq!(fx.stub.expenses()[0].cost, "50.00");
}

/// The worker does the writing, later. The list is made up front, and goes with the job.
#[tokio::test]
async fn test_a_bulk_sync_lists_its_writes_and_the_job_keeps_to_them() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let new = fx.add_transaction_with_group("New", "-21.00", DATE, None, &fx.person_ids);
    fx.service.sync_transaction(new).await.unwrap();
    choose_new_entry(new);
    let (drifted, expense) = synced(&fx, "Drifted", "-22.00").await;
    let mut there = fx.stub.expenses()[0].clone();
    there.users[1].owed_share = "1.00".to_string();
    fx.stub.take_expense(&expense);
    fx.stub.seed_expense(there);
    let before = sent(&fx.stub);
    let start = call(
        Method::POST,
        "/sync",
        json!({"items": [
            {"action": "push", "transaction_id": new},
            {"action": "push", "transaction_id": drifted},
        ]}),
    );

    let (writes, confirm) = api.ask(&start).await;
    let summaries: Vec<&str> = writes
        .iter()
        .map(|w| w["summary"].as_str().unwrap())
        .collect();
    assert_eq!(
        summaries,
        ["Add “New” to Splitwise", "Update “Drifted” on Splitwise"]
    );
    assert!(last_job_input(&fx).is_none(), "no job was queued");

    assert_status(&api.send(&start, Some(&confirm)).await, 202);
    let input: BulkSyncRequest = serde_json::from_value(last_job_input(&fx).unwrap()).unwrap();
    let tokens = input
        .confirmed_writes
        .clone()
        .expect("the job has the list");
    assert_eq!(tokens.len(), 2);

    // What the worker does with it. Dropping a token refuses that write only.
    let run = |tokens: Vec<String>| {
        let confirmed = ConfirmedWrites::new(tokens);
        let service = fx
            .service
            .with_wrapped_providers(|p| GuardedProvider::wrap(p, confirmed.clone()));
        let (pool, items, user) = (fx.pool.clone(), input.items.clone(), fx.user_id);
        async move { execute_bulk_sync(&service, &pool, user, items).await }
    };
    let report = run(tokens[..1].to_vec()).await;
    assert_eq!((report.summary.succeeded, report.summary.failed), (1, 1));
    assert_eq!(sent(&fx.stub)[0] - before[0], 1);
    assert_eq!(sent(&fx.stub)[1], before[1]);
    let report = run(tokens[1..].to_vec()).await;
    assert_eq!(report.summary.failed, 0, "{:?}", report.items);
    assert_eq!(sent(&fx.stub)[1] - before[1], 1);
}

/// API callers are not asked, and cannot put a list on a job themselves.
#[tokio::test]
async fn test_a_bulk_sync_without_the_header_carries_no_list() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let new = fx.add_transaction_with_group("New", "-21.00", DATE, None, &fx.person_ids);
    let start = call(
        Method::POST,
        "/sync",
        json!({
            "items": [{"action": "push", "transaction_id": new}],
            "confirmed_writes": ["made up"],
        }),
    );
    assert_status(&api.send(&start, None).await, 202);
    let input = last_job_input(&fx).unwrap();
    assert!(input.get("confirmed_writes").is_none(), "{}", input);
}

#[tokio::test]
async fn test_a_portfolio_sync_is_listed() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let start = call(
        Method::POST,
        "/portfolio-sync",
        json!({"account_id": fx.account_id}),
    );
    let (writes, confirm) = api.ask(&start).await;
    assert_eq!(writes[0]["action"], "fetch");
    assert_eq!(
        writes[0]["summary"],
        "Fetch the value of “Group Account” from its broker"
    );
    assert!(last_job_input(&fx).is_none());
    assert_status(&api.send(&start, Some(&confirm)).await, 202);
    assert!(last_job_input(&fx).is_some());
}

/// The list and the guard both live in the provider the sync service is given. A write
/// called from anywhere else would get past them.
#[test]
fn test_expenses_are_only_written_through_the_sync_service() {
    fn scan(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, found);
                continue;
            }
            // `rustfmt` may put the method on its own line, so ignore the white space.
            let source: String = std::fs::read_to_string(&path)
                .unwrap()
                .split_whitespace()
                .collect();
            let writes = [
                ".create_expense(credentials",
                ".create_expense(&credentials",
                ".update_expense(credentials",
                ".update_expense(&credentials",
                ".delete_expense(credentials",
                ".delete_expense(&credentials",
                ".undelete_expense(credentials",
                ".undelete_expense(&credentials",
                ".create_group(credentials",
                ".create_group(&credentials",
            ];
            if writes.iter().any(|w| source.contains(w)) {
                found.push(path.file_name().unwrap().to_string_lossy().to_string());
            }
        }
    }
    let mut found = Vec::new();
    scan(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    found.sort();
    assert_eq!(found, ["guard.rs", "split_sync_service.rs"]);
}
