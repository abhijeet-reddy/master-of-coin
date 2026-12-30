//! Ignoring drift items (#41): PUT /api/v1/drift-detection/:job_id/ignored, and what every
//! endpoint that returns a drift job then says.

use axum_test::TestServer;
use diesel::prelude::*;
use master_of_coin_backend::{
    schema::{background_jobs, transactions},
    types::{JobStatus, JobType},
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::v2_helpers::*;
use crate::common::*;

struct Fixture {
    server: TestServer,
    user: TestUser,
    drifted_tx: String,
    missing_tx: String,
}

impl Fixture {
    async fn new(label: &str) -> Self {
        let server = create_test_server().await;
        let user = new_user(&server, label).await;
        let account = create_account(&server, user.token(), "Bank", "CHECKING", "EUR").await;
        let mut ids = Vec::new();
        for amount in [-100.0, -40.0] {
            let tx = create_tx(
                &server,
                user.token(),
                str_of(&account, "id"),
                amount,
                "2026-01-15T10:00:00Z",
                None,
            )
            .await;
            ids.push(str_of(&tx, "id").to_string());
        }
        let missing_tx = ids.pop().unwrap();
        let drifted_tx = ids.pop().unwrap();
        Self {
            server,
            user,
            drifted_tx,
            missing_tx,
        }
    }

    /// One item of each kind, as the worker stores them.
    fn report(&self) -> Value {
        json!({
            "summary": {
                "total_local": 7, "total_external": 7, "synced": 5,
                "drifted": 1, "missing_on_external": 1, "missing_on_local": 1
            },
            "drifted": [{
                "transaction_id": self.drifted_tx,
                "transaction_title": "Dinner",
                "transaction_date": "2026-01-15T10:00:00Z",
                "local_amount": "-100.00",
                "external_expense_id": "501",
                "external_description": "Dinner",
                "external_cost": "100.0",
                "external_date": "2026-01-15T10:00:00Z",
                "local_splits": [
                    {
                        "person_name": "Arya", "external_user_id": "2",
                        "owed_share": "50.00", "paid_share": "0.00"
                    }
                ],
                "local_currency": "EUR",
                "external_currency": "EUR",
                "external_splits": [
                    share("1", "70.0", "100.0"),
                    share("2", "30.0", "0.0")
                ],
                "provider_type": "splitwise"
            }],
            "missing_on_external": [{
                "transaction_id": self.missing_tx,
                "transaction_title": "Taxi",
                "transaction_date": "2026-01-15T10:00:00Z",
                "amount": "-40.00",
                "splits": [
                    {"person_name": "Arya", "external_user_id": "2", "owed_share": "20.00"}
                ]
            }],
            "missing_on_local": [{
                "external_expense_id": "900",
                "description": "Groceries",
                "cost": "30.0",
                "currency_code": "EUR",
                "date": "2026-01-16T10:00:00Z",
                "users": [share("1", "15.0", "0.0"), share("2", "15.0", "30.0")],
                "provider_type": "splitwise"
            }]
        })
    }

    async fn get(&self, path: &str) -> Value {
        let response = get_authenticated(&self.server, path, self.user.token()).await;
        assert_status(&response, 200);
        extract_json(response)
    }

    async fn read(&self, job: Uuid) -> Value {
        self.get(&path(job)).await["result"].clone()
    }

    /// The report as it reads after the change.
    async fn set(&self, job: Uuid, ignored: bool, items: Value) -> Value {
        let response = put_ignored(&self.server, self.user.token(), job, ignored, items).await;
        assert_status(&response, 200);
        extract_json::<Value>(response)["result"].clone()
    }

    async fn refusal(&self, job: Uuid, items: Value) -> (u16, String) {
        let response = put_ignored(&self.server, self.user.token(), job, true, items).await;
        (response.status_code().as_u16(), response.text())
    }

    fn all_items(&self) -> Value {
        json!([
            {"transaction_id": self.drifted_tx},
            {"transaction_id": self.missing_tx},
            expense("900", "splitwise")
        ])
    }
}

fn share(user: &str, owed: &str, paid: &str) -> Value {
    json!({
        "external_user_id": user, "first_name": "User", "last_name": user,
        "owed_share": owed, "paid_share": paid
    })
}

fn expense(id: &str, provider: &str) -> Value {
    json!({"external_expense_id": id, "provider_type": provider})
}

fn path(job: Uuid) -> String {
    format!("/api/v1/drift-detection/{job}")
}

async fn put_ignored(
    server: &TestServer,
    token: &str,
    job: Uuid,
    ignored: bool,
    items: Value,
) -> axum_test::TestResponse {
    let body = json!({"ignored": ignored, "items": items});
    put_authenticated(server, &format!("{}/ignored", path(job)), token, &body).await
}

/// A finished drift check holding this report.
fn finished_job(user_id: Uuid, report: Value, input: Value) -> Uuid {
    let mut conn = get_test_db_pool().get().unwrap();
    diesel::insert_into(background_jobs::table)
        .values((
            background_jobs::user_id.eq(user_id),
            background_jobs::job_type.eq(JobType::DriftDetection),
            background_jobs::status.eq(JobStatus::Completed),
            background_jobs::input.eq(input),
            background_jobs::result.eq(report),
        ))
        .returning(background_jobs::id)
        .get_result(&mut conn)
        .unwrap()
}

/// drifted, missing on the provider, missing here, ignored
fn counts(report: &Value) -> [i64; 4] {
    let summary = &report["summary"];
    [
        "drifted",
        "missing_on_external",
        "missing_on_local",
        "ignored",
    ]
    .map(|key| summary[key].as_i64().unwrap_or(0))
}

/// Whether each item is ignored: drifted, missing on the provider, missing here
fn flags(report: &Value) -> [bool; 3] {
    ["drifted", "missing_on_external", "missing_on_local"]
        .map(|group| report[group][0]["ignored"].as_bool().unwrap())
}

#[tokio::test]
async fn test_ignored_items_leave_every_report_and_count() {
    let fx = Fixture::new("ign_all").await;
    let schedule: Value = extract_json(
        post_authenticated(
            &fx.server,
            "/api/v1/schedules",
            fx.user.token(),
            &json!({"name": "Daily", "job_type": "DRIFT_DETECTION", "cron_expr": "0 9 * * *"}),
        )
        .await,
    );
    let schedule_id = str_of(&schedule, "id");
    let older = finished_job(fx.user.id(), fx.report(), json!({}));
    let job = finished_job(
        fx.user.id(),
        fx.report(),
        json!({"schedule_id": schedule_id}),
    );
    assert_eq!(counts(&fx.read(job).await), [1, 1, 1, 0]);

    let after = fx.set(job, true, fx.all_items()).await;
    assert_eq!(counts(&after), [0, 0, 0, 3]);
    assert_eq!(flags(&after), [true, true, true]);
    // What was compared has not changed.
    assert_eq!(after["summary"]["synced"], 5);
    assert_eq!(after["summary"]["total_local"], 7);

    // A report from before, and the next check.
    let next = finished_job(fx.user.id(), fx.report(), json!({}));
    for other in [older, next] {
        assert_eq!(counts(&fx.read(other).await), [0, 0, 0, 3]);
    }

    // The history, the job page and the schedule page say the same.
    let jobs = fx.get("/api/v1/jobs").await;
    assert_eq!(jobs.as_array().unwrap().len(), 3);
    for listed in jobs.as_array().unwrap() {
        assert_eq!(counts(listed), [0, 0, 0, 3]);
    }
    let detail = fx.get(&format!("/api/v1/jobs/{job}")).await;
    assert_eq!(counts(&detail), [0, 0, 0, 3]);
    assert_eq!(counts(&detail["result"]), [0, 0, 0, 3]);
    let schedule = fx.get(&format!("/api/v1/schedules/{schedule_id}")).await;
    assert_eq!(counts(&schedule["recent_jobs"][0]), [0, 0, 0, 3]);

    // The stored report is left as the worker wrote it.
    let mut conn = get_test_db_pool().get().unwrap();
    let stored: Option<Value> = background_jobs::table
        .find(job)
        .select(background_jobs::result)
        .first(&mut conn)
        .unwrap();
    assert_eq!(stored.unwrap(), fx.report());
}

#[tokio::test]
async fn test_stop_ignoring_reports_the_item_again() {
    let fx = Fixture::new("ign_undo").await;
    let job = finished_job(fx.user.id(), fx.report(), json!({}));
    fx.set(job, true, fx.all_items()).await;

    let after = fx
        .set(job, false, json!([{"transaction_id": fx.drifted_tx}]))
        .await;
    assert_eq!(counts(&after), [1, 0, 0, 2]);
    assert_eq!(flags(&after), [false, true, true]);

    let after = fx.set(job, false, fx.all_items()).await;
    assert_eq!(counts(&after), [1, 1, 1, 0]);
}

#[tokio::test]
async fn test_an_ignored_item_comes_back_when_its_amounts_change() {
    let fx = Fixture::new("ign_change").await;
    let job = finished_job(fx.user.id(), fx.report(), json!({}));
    fx.set(job, true, fx.all_items()).await;

    // Another name, another order and another way to write the amounts are the same difference.
    let mut same = fx.report();
    same["drifted"][0]["transaction_title"] = json!("Dinner out");
    same["drifted"][0]["external_cost"] = json!("100.00");
    same["drifted"][0]["external_splits"] =
        json!([share("2", "30", "0.00"), share("1", "70.00", "100")]);
    // So is one that names the user's own share, which older reports left out (#331).
    same["drifted"][0]["own_share"] =
        json!({"external_user_id": "1", "owed_share": "50.00", "paid_share": "100.00"});
    same["missing_on_local"][0]["description"] = json!("Weekly shop");
    same["missing_on_local"][0]["cost"] = json!("30");
    let same = finished_job(fx.user.id(), same, json!({}));
    assert_eq!(counts(&fx.read(same).await), [0, 0, 0, 3]);

    let changes = [
        ("/drifted/0/local_amount", json!("-110.00"), [1, 0, 0, 2]),
        (
            "/drifted/0/local_splits/0/owed_share",
            json!("55.00"),
            [1, 0, 0, 2],
        ),
        (
            "/drifted/0/local_splits/0/paid_share",
            json!("50.00"),
            [1, 0, 0, 2],
        ),
        ("/drifted/0/external_currency", json!("USD"), [1, 0, 0, 2]),
        ("/drifted/0/external_cost", json!("120.0"), [1, 0, 0, 2]),
        (
            "/drifted/0/external_splits/1/owed_share",
            json!("35.0"),
            [1, 0, 0, 2],
        ),
        (
            "/missing_on_external/0/amount",
            json!("-41.00"),
            [0, 1, 0, 2],
        ),
        (
            "/missing_on_external/0/splits/0/owed_share",
            json!("21.00"),
            [0, 1, 0, 2],
        ),
        ("/missing_on_local/0/cost", json!("31.0"), [0, 0, 1, 2]),
        (
            "/missing_on_local/0/currency_code",
            json!("GBP"),
            [0, 0, 1, 2],
        ),
        (
            "/missing_on_local/0/users/0/owed_share",
            json!("16.0"),
            [0, 0, 1, 2],
        ),
    ];
    for (field, value, expected) in changes {
        let mut changed = fx.report();
        *changed.pointer_mut(field).unwrap() = value;
        let changed = finished_job(fx.user.id(), changed, json!({}));
        assert_eq!(counts(&fx.read(changed).await), expected, "{field}");
    }

    // Ignored again, it is the new difference that is left alone.
    let mut changed = fx.report();
    changed["drifted"][0]["external_cost"] = json!("120.0");
    let changed = finished_job(fx.user.id(), changed, json!({}));
    let after = fx
        .set(changed, true, json!([{"transaction_id": fx.drifted_tx}]))
        .await;
    assert_eq!(counts(&after), [0, 0, 0, 3]);
    assert_eq!(counts(&fx.read(job).await), [1, 0, 0, 2]);
}

#[tokio::test]
async fn test_an_ignored_expense_is_one_users_on_one_provider() {
    let fx = Fixture::new("ign_owner").await;
    let job = finished_job(fx.user.id(), fx.report(), json!({}));
    let ignored = json!([expense("900", "splitwise"), expense("900", "splitwise")]);
    assert_eq!(counts(&fx.set(job, true, ignored).await), [1, 1, 0, 1]);

    // Both providers count their expenses from 1, so ids can be equal.
    let mut other_provider = fx.report();
    other_provider["missing_on_local"][0]["provider_type"] = json!("splitpro");
    let other_provider = finished_job(fx.user.id(), other_provider, json!({}));
    assert_eq!(counts(&fx.read(other_provider).await), [1, 1, 1, 0]);

    // Everyone on an expense sees the same id.
    let friend = new_user(&fx.server, "ign_friend").await;
    let theirs = finished_job(friend.id(), fx.report(), json!({}));
    let read: Value =
        extract_json(get_authenticated(&fx.server, &path(theirs), friend.token()).await);
    assert_eq!(counts(&read["result"]), [1, 1, 1, 0]);

    let response = put_ignored(&fx.server, friend.token(), job, true, fx.all_items()).await;
    assert_status(&response, 404);
}

#[tokio::test]
async fn test_a_refused_ignore_saves_nothing() {
    let fx = Fixture::new("ign_refuse").await;
    let job = finished_job(fx.user.id(), fx.report(), json!({}));
    let drifted = json!({"transaction_id": fx.drifted_tx});

    let refused = [
        json!([]),
        json!([drifted, {"transaction_id": Uuid::new_v4()}]),
        json!([drifted, expense("900", "splitpro")]),
        json!([drifted, {"external_expense_id": "900"}]),
        json!([drifted, {}]),
        json!([{
            "transaction_id": fx.drifted_tx,
            "external_expense_id": "900",
            "provider_type": "splitwise"
        }]),
    ];
    for items in refused {
        let (status, text) = fx.refusal(job, items.clone()).await;
        assert_eq!(status, 422, "{items}: {text}");
        assert_eq!(counts(&fx.read(job).await), [1, 1, 1, 0], "{items}");
    }

    // A check that has not finished has nothing to ignore.
    let mut conn = get_test_db_pool().get().unwrap();
    diesel::update(background_jobs::table.find(job))
        .set(background_jobs::status.eq(JobStatus::Running))
        .execute(&mut conn)
        .unwrap();
    assert_eq!(fx.refusal(job, json!([drifted])).await.0, 400);
}

#[tokio::test]
async fn test_ignoring_a_transaction_deleted_since_the_check() {
    let fx = Fixture::new("ign_gone").await;
    let job = finished_job(fx.user.id(), fx.report(), json!({}));
    fx.set(job, true, json!([{"transaction_id": fx.missing_tx}]))
        .await;

    let gone: Uuid = fx.drifted_tx.parse().unwrap();
    let ignored: Uuid = fx.missing_tx.parse().unwrap();
    let mut conn = get_test_db_pool().get().unwrap();
    diesel::delete(transactions::table.filter(transactions::id.eq_any([gone, ignored])))
        .execute(&mut conn)
        .unwrap();

    let (status, text) = fx.refusal(job, fx.all_items()).await;
    assert_eq!(status, 422);
    assert!(text.contains("has been deleted"), "{text}");
    // The ignore went with its transaction, and the refused request added none.
    assert_eq!(counts(&fx.read(job).await), [1, 1, 1, 0]);
}

/// A transaction split across providers can have an item for each (#340).
#[tokio::test]
async fn test_each_provider_of_a_transaction_is_ignored_on_its_own() {
    let fx = Fixture::new("ign_across").await;
    let mut report = fx.report();
    let on = |item: &Value, provider: &str| {
        let mut item = item.clone();
        item["provider_type"] = json!(provider);
        item
    };
    let (drifted, missing) = (&report["drifted"][0], &report["missing_on_external"][0]);
    let drifted = json!([on(drifted, "splitwise"), on(drifted, "splitpro")]);
    let missing = json!([on(missing, "splitwise"), on(missing, "splitpro")]);
    report["drifted"] = drifted;
    report["missing_on_external"] = missing;
    for group in ["drifted", "missing_on_external"] {
        report["summary"][group] = json!(2);
    }
    let job = finished_job(fx.user.id(), report, json!({}));
    assert_eq!(counts(&fx.read(job).await), [2, 2, 1, 0]);

    let named = |id: &str, provider: &str| json!({"transaction_id": id, "provider_type": provider});
    let picked = json!([
        named(&fx.drifted_tx, "splitpro"),
        named(&fx.missing_tx, "splitpro")
    ]);
    let after = fx.set(job, true, picked.clone()).await;
    assert_eq!(counts(&after), [1, 1, 1, 2]);
    for group in ["drifted", "missing_on_external"] {
        assert_eq!(after[group][0]["ignored"], false, "{group}");
        assert_eq!(after[group][1]["ignored"], true, "{group}");
    }

    // The transaction alone could be either.
    for id in [&fx.drifted_tx, &fx.missing_tx] {
        let (status, text) = fx.refusal(job, json!([{"transaction_id": id}])).await;
        assert_eq!(status, 422);
        assert!(text.contains("provider_type"), "{text}");
    }

    let both = json!([
        named(&fx.missing_tx, "splitwise"),
        named(&fx.missing_tx, "splitpro")
    ]);
    assert_eq!(counts(&fx.set(job, true, both).await), [1, 0, 1, 3]);
    assert_eq!(counts(&fx.set(job, false, picked).await), [2, 1, 1, 1]);
}
