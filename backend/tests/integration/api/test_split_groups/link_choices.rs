//! Carrying out what the user chose for a split, and nothing else (#424, for #365).
//!
//! A save states `split_links`. The stub provider shows what was really sent, and the
//! database what still waits.

use super::external_writes::*;
use super::import_splits::{bank_sync, id_of, work};
use super::*;
use axum_test::TestResponse;
use http::Method;
use master_of_coin_backend::repositories::split_link_review;
use master_of_coin_backend::schema::split_link_reviews;
use master_of_coin_backend::services::drift_detection_service::detect_drift;
use master_of_coin_backend::services::split_provider::ExternalExpenseUser;
use serde_json::Value;

const YOU: &str = "900001";

/// The first friend paid the user `cost`, as somebody typed it in on the provider.
fn seed_payment(fx: &GroupFixture, id: &str, title: &str, cost: &str) {
    let user = |id: &str, paid: &str, owed: &str| ExternalExpenseUser {
        external_user_id: id.to_string(),
        first_name: "Someone".to_string(),
        last_name: "Else".to_string(),
        paid_share: paid.to_string(),
        owed_share: owed.to_string(),
    };
    fx.stub.seed_expense(ExternalExpenseDetail {
        external_expense_id: id.to_string(),
        description: title.to_string(),
        cost: cost.to_string(),
        currency_code: "EUR".to_string(),
        date: DATE.to_string(),
        users: vec![
            user(&fx.member_external_ids[0], cost, "0.00"),
            user(YOU, "0.00", cost),
        ],
        provider_type: fx.stub.provider_type(),
    });
}

/// The friend paid `amount` back.
fn payment(fx: &GroupFixture, amount: &str) -> Value {
    json!({
        "account_id": fx.account_id, "title": "Paid back", "amount": amount, "date": DATE,
        "splits": splits(fx, &[amount]),
    })
}

/// What the preview says about this body, on the only provider.
async fn look(api: &Api, body: &Value) -> Value {
    let mut row = body.clone();
    row["key"] = json!("r");
    let call = call(Method::POST, "/split-matches", json!({ "rows": [row] }));
    let response = api.send(&call, None).await;
    assert_status(&response, 200);
    extract_json::<Value>(response)["rows"][0]["providers"][0].clone()
}

/// The choice as the web app sends it, with what the user saw.
fn chosen(seen: &Value, action: Value) -> Value {
    let mut choice = action;
    choice["provider_type"] = seen["provider_type"].clone();
    choice["seen"] = seen["seen"].clone();
    json!([choice])
}

fn link(id: &str) -> Value {
    json!({ "provider_type": "splitwise", "action": "link", "expense_id": id })
}

fn plain(action: &str) -> Value {
    json!({ "provider_type": "splitwise", "action": action })
}

fn with_links(mut body: Value, links: Value) -> Value {
    body["split_links"] = links;
    body
}

fn create(body: Value) -> Call {
    call(Method::POST, "/transactions", body)
}

/// Saved, with the transaction and how its first choice ended.
fn saved(response: TestResponse) -> (Uuid, Value) {
    assert!(response.status_code().is_success(), "{}", response.text());
    let body: Value = extract_json(response);
    let id = body["id"].as_str().unwrap().parse().unwrap();
    (id, body["split_links"][0].clone())
}

/// `(reason, choice is still there)` of what waits.
fn waiting(fx: &GroupFixture, id: Uuid) -> Option<(String, bool)> {
    split_link_reviews::table
        .filter(split_link_reviews::transaction_id.eq(id))
        .select((split_link_reviews::reason, split_link_reviews::choice))
        .first::<(String, Option<Value>)>(&mut fx.pool.get().unwrap())
        .optional()
        .unwrap()
        .map(|(reason, choice)| (reason, choice.is_some()))
}

/// How many pairs a drift check calls different, before what the user ignores.
async fn drifted(fx: &GroupFixture, api: &Api) -> (usize, i64) {
    let stub: Arc<dyn SplitProviderImpl> = fx.stub.clone();
    let providers = HashMap::from([(fx.stub.provider_type(), stub)]);
    let day: DateTime<Utc> = DATE.parse().unwrap();
    let week = chrono::Duration::days(7);
    let report = detect_drift(&fx.pool, &providers, fx.user_id, day - week, day + week)
        .await
        .unwrap();
    let found = report.drifted.len();
    let job = finished_drift_job(fx, serde_json::to_value(&report).unwrap());
    let read = call(Method::GET, format!("/jobs/{job}"), Value::Null);
    let shown: Value = extract_json(api.send(&read, None).await);
    let open = shown["result"]["summary"]["drifted"].as_i64().unwrap();
    (found, open)
}

fn finished_drift_job(fx: &GroupFixture, result: Value) -> Uuid {
    use master_of_coin_backend::models::NewBackgroundJob;
    use master_of_coin_backend::repositories::background_job::BackgroundJobRepository;
    use master_of_coin_backend::types::{JobStatus, JobType};
    let job = NewBackgroundJob {
        user_id: fx.user_id,
        job_type: JobType::DriftDetection,
        status: JobStatus::Pending,
        previous_job_id: None,
        input: None,
    };
    let job = BackgroundJobRepository::create_job(&fx.pool, job).unwrap();
    BackgroundJobRepository::update_completed(&fx.pool, job.id, result).unwrap();
    job.id
}

/// The issue's example. Linking 50.00 to 49.97 changes neither, asks nothing twice, and is
/// not drift until somebody changes a figure.
#[tokio::test]
async fn test_a_linked_near_match_stays_as_it_is_on_both_sides() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    seed_payment(&fx, "near", "Settle up", "49.97");
    let body = payment(&fx, "50.00");
    let seen = look(&api, &body).await;
    let links = chosen(&seen, link("near"));

    let (id, result) = saved(
        api.send(&create(with_links(body, links)), Some("ask"))
            .await,
    );

    assert_eq!(
        result,
        json!({ "provider_type": "splitwise", "status": "synced", "expense_id": "near" })
    );
    assert_eq!(fx.linked_expense_id(id).as_deref(), Some("near"));
    assert_eq!(waiting(&fx, id), None);
    assert_eq!(sent(&fx.stub), [0; 4]);
    assert_eq!(
        stored_splits(&fx.pool, id),
        [(fx.person_ids[0], dec("-50.00"))]
    );
    assert_eq!(drifted(&fx, &api).await, (1, 0));

    // A sync leaves it, and a new title is sent without the figures of this side.
    let synced = fx.service.sync_transaction(id).await.unwrap();
    assert_eq!(synced["status"], "synced");
    let path = format!("/transactions/{id}");
    let rename = call(Method::PUT, &path, json!({ "title": "Rent share" }));
    assert_status(&api.send(&rename, None).await, 200);
    let there = fx.stub.expenses().remove(0);
    assert_eq!(
        (there.description.as_str(), dec(&there.cost)),
        ("Rent share", dec("49.97"))
    );
    assert_eq!(drifted(&fx, &api).await, (1, 0));

    // Changed on the provider: the difference is a new one, so it is reported.
    let mut changed = fx.stub.expenses().remove(0);
    fx.stub.take_expense("near");
    changed.cost = "45.00".to_string();
    changed.users[0].paid_share = "45.00".to_string();
    changed.users[1].owed_share = "45.00".to_string();
    fx.stub.seed_expense(changed);
    assert_eq!(drifted(&fx, &api).await, (1, 1));

    // A new amount here is sent as usual.
    let amount = json!({ "amount": "60.00", "splits": splits(&fx, &["60.00"]) });
    assert_status(
        &api.send(&call(Method::PUT, &path, amount), None).await,
        200,
    );
    assert_eq!(dec(&fx.stub.expenses()[0].cost), dec("60.00"));
    assert_eq!(drifted(&fx, &api).await, (0, 0));
}

/// The form showed it and the user picked it, so it isn't asked a second time. A client
/// that states it without having looked is still asked.
#[tokio::test]
async fn test_a_new_entry_picked_in_the_form_needs_no_second_question() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let body = payment(&fx, "50.00");
    let blind = create(with_links(body.clone(), json!([plain("create")])));
    let (writes, _) = api.ask(&blind).await;
    assert_eq!(writes.len(), 1);
    assert!(titles(&fx).is_empty());

    let seen = look(&api, &body).await;
    let links = chosen(&seen, plain("create"));
    let (id, result) = saved(
        api.send(&create(with_links(body, links)), Some("ask"))
            .await,
    );
    assert_eq!(result["status"], "synced");
    assert_eq!(sent(&fx.stub), [1, 0, 0, 0]);
    assert_eq!(waiting(&fx, id), None);
    assert!(fx.linked_expense_id(id).is_some());
}

/// Created as asked, even beside an expense that is exactly the same.
#[tokio::test]
async fn test_a_new_entry_is_not_turned_into_a_link() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    seed_payment(&fx, "same", "Paid back", "50.00");
    let body = payment(&fx, "50.00");
    let seen = look(&api, &body).await;
    assert_eq!(seen["preselected"]["expense_id"], "same");
    let links = chosen(&seen, plain("create"));

    let (id, _) = saved(api.send(&create(with_links(body, links)), None).await);

    assert_eq!(sent(&fx.stub), [1, 0, 0, 0]);
    assert_ne!(fx.linked_expense_id(id).as_deref(), Some("same"));
}

#[tokio::test]
async fn test_a_split_kept_here_or_left_for_later_sends_nothing() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    seed_payment(&fx, "same", "Paid back", "50.00");
    for (action, status, waits) in [
        ("local", "local", None),
        ("review", "waiting", Some(("not_asked".to_string(), false))),
    ] {
        let body = with_links(payment(&fx, "50.00"), json!([plain(action)]));
        let (id, result) = saved(api.send(&create(body), Some("ask")).await);
        assert_eq!(result["status"], status);
        assert_eq!(waiting(&fx, id), waits);

        // An edit doesn't send it either.
        let path = format!("/transactions/{id}");
        let rename = call(Method::PUT, path, json!({ "title": "Other" }));
        assert_status(&api.send(&rename, Some("ask")).await, 200);
        assert_eq!(fx.linked_expense_id(id), None, "{action}");
        assert_eq!(sent(&fx.stub), [0; 4], "{action}");
    }
}

/// Each provider has its own choice: one kept here doesn't keep the other.
#[tokio::test]
async fn test_each_provider_has_its_own_choice() {
    let fx = fixture();
    let (service, splitpro, _, nikil) = with_splitpro_nikil(&fx);
    let api = Api::with_service(&fx, service.clone()).await;
    let mut body = payment(&fx, "50.00");
    body["splits"] = json!([
        { "person_id": fx.person_ids[0], "amount": "20.00" },
        { "person_id": nikil, "amount": "30.00" },
    ]);
    body["split_links"] = json!([
        plain("local"),
        { "provider_type": "splitpro", "action": "create" },
    ]);

    let response = api.send(&create(body), None).await;
    assert_status(&response, 201);
    let answer: Value = extract_json(response);
    let statuses: Vec<&Value> = answer["split_links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["status"])
        .collect();
    assert_eq!(statuses, ["local", "synced"]);
    assert_eq!((fx.stub.created_count(), splitpro.created_count()), (0, 1));

    let id: Uuid = answer["id"].as_str().unwrap().parse().unwrap();
    let rename = json!({ "title": "Other" });
    let edit = call(Method::PUT, format!("/transactions/{id}"), rename);
    assert_status(&api.send(&edit, None).await, 200);
    assert_eq!(fx.stub.created_count(), 0);
    assert_eq!(splitpro.updated_expense_ids().len(), 1);

    // Somebody added on the provider that is kept out is kept out too.
    let more = json!({ "splits": [
        { "person_id": fx.person_ids[0], "amount": "10.00" },
        { "person_id": fx.person_ids[1], "amount": "10.00" },
        { "person_id": nikil, "amount": "30.00" },
    ] });
    let edit = call(Method::PUT, format!("/transactions/{id}"), more);
    assert_status(&api.send(&edit, None).await, 200);
    assert_eq!(fx.stub.created_count(), 0);
}

/// What waited for a provider goes when nobody on it is left in the split.
#[tokio::test]
async fn test_nothing_waits_for_people_who_were_taken_out() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let body = with_links(payment(&fx, "50.00"), json!([plain("review")]));
    let (id, _) = saved(api.send(&create(body), None).await);
    assert!(waiting(&fx, id).is_some());

    let alone = json!({ "splits": [] });
    let edit = call(Method::PUT, format!("/transactions/{id}"), alone);
    assert_status(&api.send(&edit, None).await, 200);
    assert_eq!(waiting(&fx, id), None);
}

/// Something happened between the look and the save: nothing is saved, and the answer has
/// what is there now.
#[tokio::test]
async fn test_a_choice_that_no_longer_holds_saves_nothing() {
    for header in [None, Some("ask")] {
        let fx = fixture();
        let api = Api::new(&fx).await;
        let body = payment(&fx, "50.00");

        // Nothing was there, so a new entry was picked. Then the friend added it.
        let seen = look(&api, &body).await;
        assert_eq!(seen["preselected"], json!({ "action": "create" }));
        seed_payment(&fx, "new", "Settle up", "50.00");
        let links = chosen(&seen, plain("create"));
        let save = create(with_links(body.clone(), links));
        let response = api.send(&save, header).await;
        assert_status(&response, 428);
        let answer: Value = extract_json(response);
        let changed = &answer["links"][0];
        assert_eq!(changed["why"], "changed");
        assert_eq!(
            (&changed["index"], &changed["title"]),
            (&json!(0), &json!("Paid back"))
        );
        assert_eq!(changed["suggestions"][0]["expense_id"], "new");
        assert_eq!(changed["preselected"]["expense_id"], "new");

        // What the answer lists can be picked straight away. By then it is gone.
        let links = chosen(changed, link("new"));
        fx.stub.take_expense("new");
        let save = create(with_links(body.clone(), links));
        let response = api.send(&save, header).await;
        assert_status(&response, 428);
        assert_eq!(extract_json::<Value>(response)["links"][0]["why"], "gone");

        assert!(titles(&fx).is_empty());
        assert_eq!(sent(&fx.stub), [0; 4]);
    }
}

/// Two windows, one expense: the second save is told that it is taken.
#[tokio::test]
async fn test_an_expense_linked_meanwhile_is_gone() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    seed_payment(&fx, "one", "Paid back", "50.00");
    let body = payment(&fx, "50.00");
    let seen = look(&api, &body).await;
    let save = create(with_links(body.clone(), chosen(&seen, link("one"))));
    saved(api.send(&save, None).await);

    let response = api.send(&save, None).await;
    assert_status(&response, 428);
    assert_eq!(extract_json::<Value>(response)["links"][0]["why"], "gone");
    assert_eq!(titles(&fx).len(), 1);

    // Stated without having looked, it is saved and waits with the reason.
    let blind = create(with_links(body, json!([link("one")])));
    let (id, result) = saved(api.send(&blind, None).await);
    assert_eq!(result["status"], "waiting");
    let detail = result["detail"].as_str().unwrap();
    assert!(detail.contains("linked to another transaction"), "{detail}");
    assert_eq!(waiting(&fx, id), Some(("link_failed".to_string(), true)));
    assert_eq!(fx.linked_expense_id(id), None);
}

/// A provider that is down never blocks a save, and never counts as "nothing there".
#[tokio::test]
async fn test_a_provider_that_is_down_at_the_save_is_asked_about_later() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let body = payment(&fx, "50.00");
    let seen = look(&api, &body).await;
    fx.stub.fail_searches(Some("down"));

    let links = chosen(&seen, plain("create"));
    let (id, result) = saved(
        api.send(&create(with_links(body, links)), Some("ask"))
            .await,
    );

    assert_eq!(result["status"], "waiting");
    assert_eq!(waiting(&fx, id), Some(("unreachable".to_string(), false)));
    fx.stub.fail_searches(None);
    let synced = fx.service.sync_transaction(id).await.unwrap();
    assert_eq!(synced["status"], "needs_review");
    assert_eq!(sent(&fx.stub), [0; 4]);
}

/// Trying a failed choice again does the same thing once, also when the provider did add
/// the expense and only its answer was lost.
#[tokio::test]
async fn test_a_failed_new_entry_is_tried_again_without_a_double() {
    for lost in [false, true] {
        let fx = fixture();
        let api = Api::new(&fx).await;
        if lost {
            fx.stub.lose_create_responses(true);
        } else {
            fx.stub.fail_creates(Some("over capacity"));
        }
        let body = with_links(payment(&fx, "50.00"), json!([plain("create")]));
        let (id, result) = saved(api.send(&create(body), None).await);
        assert_eq!(result["status"], "waiting", "lost: {lost}");
        assert_eq!(waiting(&fx, id), Some(("link_failed".to_string(), true)));

        fx.stub.lose_create_responses(false);
        fx.stub.fail_creates(None);
        fx.service.sync_transaction(id).await.unwrap();
        fx.service.sync_transaction(id).await.unwrap();

        assert_eq!(fx.stub.expenses().len(), 1, "lost: {lost}");
        assert!(fx.linked_expense_id(id).is_some());
        assert_eq!(waiting(&fx, id), None);
    }
}

/// The answer to a save was lost and the app sends it again. By then the new expense is
/// there, so looking again would call it a change.
#[tokio::test]
async fn test_a_save_sent_twice_is_done_once() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let body = payment(&fx, "50.00");
    let seen = look(&api, &body).await;
    let save = create(with_links(body, chosen(&seen, plain("create"))));
    let key = Uuid::new_v4().to_string();

    let (first, _) = saved(api.send_with(&save, Some("ask"), Some(&key)).await);
    let (second, _) = saved(api.send_with(&save, Some("ask"), Some(&key)).await);

    assert_eq!(first, second);
    assert_eq!(titles(&fx).len(), 1);
    assert_eq!(sent(&fx.stub), [1, 0, 0, 0]);
}

/// An edit answers what waited, and an edit that says nothing makes an old choice stale.
#[tokio::test]
async fn test_an_edit_can_state_the_choice() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let body = with_links(payment(&fx, "50.00"), json!([link("missing")]));
    let (id, _) = saved(api.send(&create(body), None).await);
    assert_eq!(waiting(&fx, id), Some(("link_failed".to_string(), true)));

    let path = format!("/transactions/{id}");
    let amount = json!({ "amount": "40.00", "splits": splits(&fx, &["40.00"]) });
    let edit = call(Method::PUT, &path, amount);
    assert_status(&api.send(&edit, None).await, 200);
    assert_eq!(waiting(&fx, id), Some(("changed".to_string(), false)));
    assert_eq!(sent(&fx.stub), [0; 4]);

    seed_payment(&fx, "right", "Settle up", "40.01");
    let mut now = payment(&fx, "40.00");
    now["transaction_id"] = json!(id);
    let seen = look(&api, &now).await;
    let edit = json!({ "split_links": chosen(&seen, link("right")) });
    let (_, result) = saved(api.send(&call(Method::PUT, &path, edit), Some("ask")).await);
    assert_eq!(result["expense_id"], "right");
    assert_eq!(waiting(&fx, id), None);
    assert_eq!(sent(&fx.stub), [0; 4]);

    // It has its expense now, so there is nothing left to choose.
    let again = json!({ "split_links": [link("other")] });
    assert_status(&api.send(&call(Method::PUT, &path, again), None).await, 409);
}

/// Something a friend paid: linking takes nothing over when the figures differ.
#[tokio::test]
async fn test_something_someone_else_paid_can_be_linked() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    seed_payment(&fx, "bill", "Dinner", "20.50");
    let body = json!({
        "title": "Dinner", "amount": -20.0, "date": DATE,
        "payer_person_id": fx.person_ids[0], "currency": "EUR",
    });
    let mut row = body.clone();
    row["paid_by_other"] = json!({ "payer_person_id": fx.person_ids[0], "currency": "EUR" });
    let seen = look(&api, &row).await;
    let links = chosen(&seen, link("bill"));

    let save = call(Method::POST, "/debt-transactions", with_links(body, links));
    let (id, result) = saved(api.send(&save, Some("ask")).await);

    assert_eq!(result["status"], "synced");
    assert_eq!(fx.linked_expense_id(id).as_deref(), Some("bill"));
    assert_eq!(sent(&fx.stub), [0; 4]);
    let amount: BigDecimal = transactions::table
        .find(id)
        .select(transactions::amount)
        .first(&mut fx.pool.get().unwrap())
        .unwrap();
    assert_eq!(amount, dec("-20.00"));
}

#[tokio::test]
async fn test_each_row_of_a_bank_import_has_its_own_choice() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    seed_payment(&fx, "near", "Settle up", "49.97");
    let sync = bank_sync(&fx, &["linked", "new", "kept", "later", "plain"]).await;
    let row = |title: &str, amount: &str| {
        let mut row = payment(&fx, amount);
        row["title"] = json!(title);
        row["external_transaction_id"] = json!(title);
        row
    };
    let linked = row("linked", "50.00");
    let new = row("new", "80.00");
    let seen_linked = look(&api, &linked).await;
    let seen_new = look(&api, &new).await;
    let mut plain_row = row("plain", "5.00");
    plain_row["splits"] = json!([]);
    let rows = [
        with_links(linked, chosen(&seen_linked, link("near"))),
        with_links(new, chosen(&seen_new, plain("create"))),
        with_links(row("kept", "20.00"), json!([plain("local")])),
        with_links(row("later", "30.00"), json!([plain("review")])),
        plain_row,
    ];
    let path = format!("/bank-providers/sync/{sync}/imports");
    let import = call(Method::POST, path, json!({ "transactions": rows }));

    assert_status(&api.send(&import, Some("ask")).await, 202);
    let (_, report) = work(&fx).await;

    assert_eq!(report["summary"]["created"], 5, "{report:#}");
    assert_eq!(sent(&fx.stub), [1, 0, 0, 0]);
    let expense = |title: &str| fx.linked_expense_id(id_of(&fx, title));
    assert_eq!(expense("linked").as_deref(), Some("near"));
    assert!(expense("new").is_some());
    assert_eq!((expense("kept"), expense("later")), (None, None));
    assert_eq!(waiting(&fx, id_of(&fx, "kept")), None);
    assert!(waiting(&fx, id_of(&fx, "later")).is_some());
}

#[tokio::test]
async fn test_a_file_import_is_checked_as_a_whole() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    seed_payment(&fx, "one", "Settle up", "50.00");
    let import = |rows: Value| {
        call(
            Method::POST,
            "/transactions/bulk-create",
            json!({ "account_id": fx.account_id, "transactions": rows }),
        )
    };
    let body = payment(&fx, "50.00");
    let seen = look(&api, &body).await;
    let row = with_links(body.clone(), chosen(&seen, link("one")));

    // One expense can't be two rows.
    let response = api.send(&import(json!([row, row])), None).await;
    assert_status(&response, 422);

    fx.stub.take_expense("one");
    let mut plain_row = body.clone();
    plain_row["splits"] = json!([]);
    let response = api.send(&import(json!([plain_row, row])), None).await;
    assert_status(&response, 428);
    let answer: Value = extract_json(response);
    assert_eq!(answer["links"][0]["index"], 1);
    assert!(titles(&fx).is_empty());

    seed_payment(&fx, "one", "Settle up", "50.00");
    let response = api
        .send(&import(json!([plain_row, row])), Some("ask"))
        .await;
    assert_status(&response, 200);
    assert_eq!(titles(&fx).len(), 2);
}

#[tokio::test]
async fn test_a_choice_that_makes_no_sense_is_refused() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let body = payment(&fx, "50.00");
    let mut skipped = with_links(body.clone(), json!([plain("create")]));
    skipped["skip_split_sync"] = json!(true);
    let mut alone = with_links(body.clone(), json!([plain("create")]));
    alone["splits"] = json!([]);
    let elsewhere = json!([{ "provider_type": "splitpro", "action": "create" }]);

    for refused in [
        skipped,
        alone,
        with_links(body.clone(), elsewhere),
        with_links(body.clone(), json!([plain("create"), plain("local")])),
    ] {
        assert_status(&api.send(&create(refused), None).await, 422);
    }
    // An expense that is shared with somebody else is not this one.
    let mut other = with_links(body, json!([link("mine")]));
    other["splits"][0]["person_id"] = json!(fx.person_ids[1]);
    seed_payment(&fx, "mine", "Paid back", "50.00");
    let (id, result) = saved(api.send(&create(other), None).await);
    assert_eq!(result["status"], "waiting");
    assert_eq!(fx.linked_expense_id(id), None);
    assert_eq!(titles(&fx).len(), 1);
    assert_eq!(sent(&fx.stub), [0; 4]);

    let provider_id = split_link_reviews::table
        .filter(split_link_reviews::transaction_id.eq(id))
        .select(split_link_reviews::split_provider_id)
        .first::<Uuid>(&mut fx.pool.get().unwrap())
        .unwrap();
    let review = split_link_review::find(&fx.pool, id, provider_id)
        .unwrap()
        .unwrap();
    assert!(review.attempted);
    assert!(review.detail.unwrap().contains("not shared with anybody"));
}

/// The rule of #365: nothing is linked and nothing is added unless somebody said so. A
/// client that doesn't is told that it waits.
#[tokio::test]
async fn test_a_save_that_states_nothing_waits_in_the_list() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    seed_payment(&fx, "same", "Settle up", "50.00");
    let asked = Some(("not_asked".to_string(), false));

    let (id, result) = saved(api.send(&create(payment(&fx, "50.00")), Some("ask")).await);
    assert_eq!(
        result,
        json!({ "provider_type": "splitwise", "status": "waiting" })
    );
    assert_eq!(waiting(&fx, id), asked);

    // Neither an edit nor the Sync button picks something.
    let path = format!("/transactions/{id}");
    let edit = call(Method::PUT, &path, json!({ "title": "Other" }));
    assert_status(&api.send(&edit, Some("ask")).await, 200);
    let sync = call(Method::POST, format!("{path}/sync-split"), Value::Null);
    let answer: Value = extract_json(api.send(&sync, Some("ask")).await);
    assert_eq!(answer["status"], "needs_review");
    assert_eq!(waiting(&fx, id), asked);
    assert_eq!(fx.linked_expense_id(id), None);

    let debt = json!({
        "title": "Dinner", "amount": -20.0, "date": DATE,
        "payer_person_id": fx.person_ids[0], "currency": "EUR",
    });
    let save = call(Method::POST, "/debt-transactions", debt);
    let (debt, _) = saved(api.send(&save, Some("ask")).await);
    assert_eq!(waiting(&fx, debt), asked);

    let mut skipped = payment(&fx, "50.00");
    skipped["skip_split_sync"] = json!(true);
    let (skipped, _) = saved(api.send(&create(skipped), Some("ask")).await);
    assert_eq!(waiting(&fx, skipped), None);
    assert_eq!(sent(&fx.stub), [0; 4]);
}

/// A transaction from before the update isn't listed until somebody touches it.
#[tokio::test]
async fn test_an_old_split_is_listed_once_it_is_synced_by_hand() {
    let fx = fixture();
    let people = &fx.person_ids[..1];
    let id = fx.add_transaction_with_group("Old", "-20.00", DATE, None, people);
    assert_eq!(waiting(&fx, id), None);
    let answer = fx.service.sync_transaction(id).await.unwrap();
    assert_eq!(answer["status"], "needs_review");
    assert_eq!(waiting(&fx, id), Some(("not_asked".to_string(), false)));
    assert_eq!(sent(&fx.stub), [0; 4]);
}

/// The linked expense was deleted on the provider. A sync used to add a new one.
#[tokio::test]
async fn test_an_expense_that_was_deleted_there_is_asked_about() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let mut debt = json!({
        "title": "Dinner", "amount": -20.0, "date": DATE,
        "payer_person_id": fx.person_ids[0], "currency": "EUR",
    });
    debt["split_links"] = json!([plain("create")]);
    let own = with_links(payment(&fx, "50.00"), json!([plain("create")]));
    for save in [create(own), call(Method::POST, "/debt-transactions", debt)] {
        let (id, _) = saved(api.send(&save, None).await);
        fx.stub.take_expense(&fx.linked_expense_id(id).unwrap());
        let before = sent(&fx.stub);

        let answer = fx.service.sync_transaction(id).await.unwrap();

        assert_eq!(answer["status"], "needs_review");
        assert_eq!(sent(&fx.stub), before);
        assert_eq!(waiting(&fx, id), Some(("link_failed".to_string(), false)));
        let row = &read(&api, "/split-links").await[0];
        assert_eq!(row["transaction_id"], json!(id));
        let answer = json!([{ "id": row["id"], "action": "create" }]);
        let ended: Vec<Value> = extract_json(api.send(&resolve(answer), None).await);
        assert_eq!(ended[0]["status"], "synced");
        assert!(fx.linked_expense_id(id).is_some());
        assert!(read(&api, "/split-links").await.is_empty());
    }
}

fn get(path: &str) -> Call {
    call(Method::GET, path, Value::Null)
}

async fn read(api: &Api, path: &str) -> Vec<Value> {
    let response = api.send(&get(path), None).await;
    assert_status(&response, 200);
    extract_json(response)
}

fn resolve(answers: Value) -> Call {
    call(
        Method::POST,
        "/split-links/resolve",
        json!({ "links": answers }),
    )
}

/// The page: what waits and why, what is on the provider now, and many answers at once.
#[tokio::test]
async fn test_what_waits_is_listed_and_answered_together() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let mut ids = Vec::new();
    for amount in ["10.00", "200.00", "3000.00", "40000.00"] {
        let mut body = with_links(payment(&fx, amount), json!([plain("review")]));
        body["title"] = json!(amount);
        ids.push(saved(api.send(&create(body), None).await).0);
    }
    seed_payment(&fx, "near", "Settle up", "10.02");
    seed_payment(&fx, "goes", "Settle up", "3000.00");

    let waiting_rows = read(&api, "/split-links").await;
    assert_eq!(waiting_rows.len(), 4);
    let row = |title: &str| waiting_rows.iter().find(|r| r["title"] == title).unwrap();
    let first = row("10.00");
    assert_eq!(first["transaction_id"], json!(ids[0]));
    assert_eq!(first["amount"], "10.00");
    assert_eq!(first["currency"], "EUR");
    assert_eq!(first["is_debt"], false);
    assert_eq!(first["provider_type"], "splitwise");
    assert_eq!(first["reason"], "not_asked");
    assert_eq!(first["people"], json!(["Group Member 1"]));

    let found = read(&api, "/split-links/matches").await;
    let now = |title: &str| {
        let id = &row(title)["id"];
        found.iter().find(|m| m["id"] == *id).unwrap()
    };
    assert_eq!(now("10.00")["suggestions"][0]["expense_id"], "near");
    assert_eq!(now("10.00")["preselected"], Value::Null);
    assert_eq!(now("200.00")["preselected"], json!({ "action": "create" }));
    assert_eq!(now("3000.00")["preselected"]["expense_id"], "goes");

    // One of them is deleted on the provider before the answers are sent.
    fx.stub.take_expense("goes");
    let answer = |title: &str, mut choice: Value| {
        choice["id"] = row(title)["id"].clone();
        choice["seen"] = now(title)["seen"].clone();
        choice
    };
    let answers = json!([
        answer("40000.00", json!({ "action": "local" })),
        answer("10.00", json!({ "action": "link", "expense_id": "near" })),
        answer("200.00", json!({ "action": "create" })),
        answer("3000.00", json!({ "action": "link", "expense_id": "goes" })),
        { "id": Uuid::new_v4(), "action": "create" },
    ]);
    // Picked from what was shown, so nothing is asked again.
    let response = api.send(&resolve(answers), Some("ask")).await;
    assert_status(&response, 200);
    let ended: Vec<Value> = extract_json(response);
    let statuses: Vec<&Value> = ended.iter().map(|r| &r["status"]).collect();
    assert_eq!(statuses, ["local", "synced", "synced", "changed", "gone"]);
    assert_eq!(ended[1]["id"], row("10.00")["id"]);

    assert_eq!(sent(&fx.stub), [1, 0, 0, 0]);
    assert_eq!(fx.linked_expense_id(ids[0]).as_deref(), Some("near"));
    assert!(fx.linked_expense_id(ids[1]).is_some());
    let left = read(&api, "/split-links").await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["title"], "3000.00");
}

/// One answer that fails keeps its row with the reason, and the next one still goes.
#[tokio::test]
async fn test_an_answer_that_fails_leaves_only_its_own_row() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    for amount in ["10.00", "200.00"] {
        let body = with_links(payment(&fx, amount), json!([plain("review")]));
        saved(api.send(&create(body), None).await);
    }
    seed_payment(&fx, "right", "Settle up", "200.00");
    let rows = read(&api, "/split-links").await;
    let id = |amount: &str| rows.iter().find(|r| r["amount"] == amount).unwrap()["id"].clone();

    let answers = json!([
        { "id": id("10.00"), "action": "link", "expense_id": "missing" },
        { "id": id("200.00"), "action": "link", "expense_id": "right" },
    ]);
    let ended: Vec<Value> = extract_json(api.send(&resolve(answers), None).await);
    assert_eq!(ended[0]["status"], "waiting");
    let detail = ended[0]["detail"].as_str().unwrap();
    assert!(detail.contains("was deleted there"), "{detail}");
    assert_eq!(ended[1]["status"], "synced");
    let left = read(&api, "/split-links").await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["reason"], "link_failed");
    assert_eq!(left[0]["detail"], detail);

    // Down now: it says so, and the choice made from it can't be sent by accident.
    fx.stub.fail_searches(Some("down"));
    let found = read(&api, "/split-links/matches?fresh=true").await;
    assert_eq!(found[0]["status"], "unreachable");
    assert_eq!(found[0]["preselected"], Value::Null);
}

#[tokio::test]
async fn test_only_the_users_own_open_splits_are_listed() {
    let fx = fixture();
    let api = Api::new(&fx).await;
    let body = with_links(payment(&fx, "50.00"), json!([plain("review")]));
    let (id, _) = saved(api.send(&create(body), None).await);
    let review = read(&api, "/split-links").await[0]["id"].clone();

    let stranger = fixture();
    let theirs = Api::new(&stranger).await;
    assert!(read(&theirs, "/split-links").await.is_empty());
    assert!(read(&theirs, "/split-links/matches").await.is_empty());
    let answer = json!([{ "id": review, "action": "create" }]);
    let ended: Vec<Value> = extract_json(theirs.send(&resolve(answer), None).await);
    assert_eq!(ended[0]["status"], "gone");
    assert_eq!(sent(&fx.stub), [0; 4]);
    assert_status(&theirs.send(&resolve(json!([])), None).await, 422);

    // In the trash it waits for nothing, and it is back after a restore.
    let trash = call(Method::DELETE, format!("/transactions/{id}"), Value::Null);
    assert!(api.send(&trash, None).await.status_code().is_success());
    assert!(read(&api, "/split-links").await.is_empty());
    let restore = call(
        Method::POST,
        format!("/transactions/{id}/restore"),
        Value::Null,
    );
    assert!(api.send(&restore, None).await.status_code().is_success());
    assert_eq!(read(&api, "/split-links").await.len(), 1);
    assert_eq!(sent(&fx.stub), [0; 4]);
}
