//! What a split may already be on, shown before it is saved (#422, for #365).
//!
//! Everything goes through `POST /split-matches` with the stub provider. It must never write.

use super::drift::{BOTH, add_split, fixture};
use super::*;
use axum_test::{TestResponse, TestServer};
use master_of_coin_backend::services::split_provider::ExternalExpenseUser;
use serde_json::Value;

const DAY: &str = "2026-12-24T18:30:00Z";
const YOU: &str = "900001";

struct Scene {
    fx: GroupFixture,
    service: SplitSyncService,
    token: String,
}

impl Scene {
    fn new(provider_type: SplitProviderType) -> Self {
        Self::with(fixture(provider_type))
    }

    fn with(fx: GroupFixture) -> Self {
        Self {
            service: fx.service.clone(),
            token: fixture_token(&fx),
            fx,
        }
    }

    fn friend(&self, index: usize) -> &str {
        &self.fx.member_external_ids[index]
    }

    /// An expense that is on the provider. Each user is `(id, paid, owes)`.
    fn seed(&self, id: &str, title: &str, day: &str, cost: &str, users: &[(&str, &str, &str)]) {
        self.seed_in("EUR", id, title, day, cost, users);
    }

    fn seed_in(
        &self,
        currency: &str,
        id: &str,
        title: &str,
        day: &str,
        cost: &str,
        users: &[(&str, &str, &str)],
    ) {
        self.fx
            .stub
            .seed_expense(expense(currency, id, title, day, cost, users));
    }

    /// The first friend paid the user `cost` on `day`.
    fn seed_payment(&self, id: &str, title: &str, day: &str, cost: &str) {
        let users = [(self.friend(0), cost, "0.00"), (YOU, "0.00", cost)];
        self.seed(id, title, day, cost, &users);
    }

    /// A row on the fixture's account, split with the first people.
    fn row(&self, key: &str, amount: &str, shares: &[&str]) -> Value {
        let splits: Vec<Value> = self
            .fx
            .person_ids
            .iter()
            .zip(shares)
            .map(|(person_id, amount)| json!({ "person_id": person_id, "amount": amount }))
            .collect();
        json!({
            "key": key, "title": "Payment", "amount": amount, "date": DAY,
            "account_id": self.fx.account_id, "splits": splits,
        })
    }

    async fn post(&self, rows: &[Value]) -> TestResponse {
        let server: TestServer = create_test_server_with_split_sync(self.service.clone()).await;
        let body = json!({ "rows": rows });
        post_authenticated(&server, "/api/v1/split-matches", &self.token, &body).await
    }

    async fn preview(&self, rows: &[Value]) -> Vec<Value> {
        let response = self.post(rows).await;
        assert_status(&response, 200);
        let answer: Value = response.json();
        assert_eq!(self.fx.stub.created_count(), 0);
        assert_eq!(self.fx.stub.updated_expense_ids(), [""; 0]);
        assert_eq!(self.fx.stub.deleted_expense_ids(), [""; 0]);
        answer["rows"].as_array().unwrap().clone()
    }

    /// The only provider's answer to the only row.
    async fn preview_one(&self, row: Value) -> Value {
        let rows = self.preview(&[row]).await;
        assert_eq!(rows[0]["providers"].as_array().unwrap().len(), 1);
        rows[0]["providers"][0].clone()
    }

    /// Forget what was read a moment ago, as a minute does.
    fn forget_reads(&mut self) {
        let stub: Arc<dyn SplitProviderImpl> = self.fx.stub.clone();
        self.service = SplitSyncService::with_providers(
            self.fx.pool.clone(),
            HashMap::from([(self.fx.stub.provider_type(), stub)]),
        );
    }
}

fn expense(
    currency: &str,
    id: &str,
    title: &str,
    day: &str,
    cost: &str,
    users: &[(&str, &str, &str)],
) -> ExternalExpenseDetail {
    ExternalExpenseDetail {
        external_expense_id: id.to_string(),
        description: title.to_string(),
        cost: cost.to_string(),
        currency_code: currency.to_string(),
        date: format!("{day}T09:00:00Z"),
        users: users
            .iter()
            .map(|(id, paid, owed)| ExternalExpenseUser {
                external_user_id: id.to_string(),
                first_name: "Someone".to_string(),
                last_name: "Else".to_string(),
                paid_share: paid.to_string(),
                owed_share: owed.to_string(),
            })
            .collect(),
        provider_type: SplitProviderType::Splitwise,
    }
}

fn ids(answer: &Value) -> Vec<&str> {
    let suggestions = answer["suggestions"].as_array().unwrap();
    suggestions
        .iter()
        .map(|s| s["expense_id"].as_str().unwrap())
        .collect()
}

fn link_to(id: &str) -> Value {
    json!({ "action": "link", "expense_id": id })
}

fn create() -> Value {
    json!({ "action": "create" })
}

/// The issue's example: 50.00 came in, and the friend had written down 49.97.
#[tokio::test]
async fn test_a_near_match_is_suggested_with_the_reason_and_not_picked() {
    for provider in BOTH {
        let scene = Scene::new(provider);
        scene.seed_payment("near", "Settle up", "2026-12-23", "49.97");

        let answer = scene.preview_one(scene.row("r", "50.00", &["50.00"])).await;

        assert_eq!(answer["status"], "checked");
        assert_eq!(answer["preselected"], Value::Null);
        let suggestion = &answer["suggestions"][0];
        assert_eq!(suggestion["title"], "Settle up");
        assert_eq!(suggestion["cost"], "49.97");
        assert_eq!(suggestion["currency"], "EUR");
        assert_eq!(suggestion["exact"], false);
        assert_eq!(
            suggestion["reasons"],
            json!([{ "kind": "amount", "difference": "-0.03" }, { "kind": "date", "days": -1 }])
        );
        assert_eq!(
            suggestion["people"],
            json!([
                { "name": "Group Member 1", "is_you": false, "paid": "49.97", "owed": "0.00" },
                { "name": "Someone Else", "is_you": true, "paid": "0.00", "owed": "49.97" },
            ])
        );
    }
}

#[tokio::test]
async fn test_the_only_exact_match_comes_first_and_is_picked() {
    for provider in BOTH {
        let scene = Scene::new(provider);
        scene.seed_payment("near", "Payment", "2026-12-24", "49.97");
        scene.seed_payment("exact", "Something else", "2026-12-22", "50.0");

        let answer = scene.preview_one(scene.row("r", "50.00", &["50.00"])).await;

        assert_eq!(ids(&answer), ["exact", "near"]);
        assert_eq!(answer["suggestions"][0]["exact"], true);
        assert_eq!(
            answer["suggestions"][0]["reasons"],
            json!([{ "kind": "date", "days": -2 }])
        );
        assert_eq!(answer["preselected"], link_to("exact"));
    }
}

#[tokio::test]
async fn test_two_exact_matches_are_for_the_user_to_pick() {
    let scene = Scene::new(SplitProviderType::Splitwise);
    scene.seed_payment("a", "Taxi back", "2026-12-24", "50.00");
    scene.seed_payment("b", "payment", "2026-12-24", "50.00");

    let answer = scene.preview_one(scene.row("r", "50.00", &["50.00"])).await;

    assert_eq!(ids(&answer), ["b", "a"], "the same title first");
    assert_eq!(answer["preselected"], Value::Null);
}

/// Nothing like it: the amount is too far off, the day is, or it is with someone else.
#[tokio::test]
async fn test_a_new_entry_is_picked_when_nothing_is_like_it() {
    for provider in BOTH {
        let scene = Scene::new(provider);
        scene.seed_payment("dearer", "Payment", "2026-12-24", "52.51");
        scene.seed_payment("cheaper", "Payment", "2026-12-24", "47.49");
        scene.seed_payment("late", "Payment", "2027-01-01", "50.00");
        scene.seed_payment("early", "Payment", "2026-12-16", "50.00");
        let other = [(scene.friend(1), "50.00", "0.00"), (YOU, "0.00", "50.00")];
        scene.seed("other", "Payment", "2026-12-24", "50.00", &other);
        let without_you = [
            (scene.friend(0), "50.00", "0.00"),
            (scene.friend(1), "0.00", "50.00"),
        ];
        scene.seed("theirs", "Payment", "2026-12-24", "50.00", &without_you);

        let answer = scene.preview_one(scene.row("r", "50.00", &["50.00"])).await;

        assert_eq!(ids(&answer), [""; 0]);
        assert_eq!(answer["not_compared"], 0);
        assert_eq!(answer["preselected"], create());
    }
}

/// The edges of "similar": 5% above 40.00, 2.00 below it, and seven days either way. The
/// same figures more than three days apart are not exact.
#[tokio::test]
async fn test_what_is_just_similar_enough_is_suggested() {
    let scene = Scene::new(SplitProviderType::Splitwise);
    scene.seed_payment("5%", "Payment", "2026-12-24", "52.50");
    scene.seed_payment("week", "Payment", "2026-12-31", "50.00");
    scene.seed_payment("4 days", "Payment", "2026-12-20", "50.00");

    let answer = scene.preview_one(scene.row("r", "50.00", &["50.00"])).await;

    assert_eq!(ids(&answer), ["4 days", "week", "5%"]);
    let exact: Vec<&Value> = answer["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| &s["exact"])
        .collect();
    assert_eq!(exact, [false, false, false]);
    assert_eq!(answer["preselected"], Value::Null);

    let scene = Scene::new(SplitProviderType::Splitwise);
    scene.seed_payment("2.00", "Payment", "2026-12-24", "12.00");
    let answer = scene.preview_one(scene.row("r", "10.00", &["10.00"])).await;
    assert_eq!(ids(&answer), ["2.00"]);
}

#[tokio::test]
async fn test_each_difference_is_named_and_the_same_people_come_first() {
    let scene = Scene::new(SplitProviderType::Splitwise);
    let (arya, jon, sam) = (scene.friend(0), scene.friend(1), scene.friend(2));
    let day = "2026-12-24";
    let same = [
        (YOU, "30.00", "10.00"),
        (arya, "0.00", "10.00"),
        (jon, "0.00", "10.00"),
    ];
    scene.seed("exact", "Pizza", day, "30.00", &same);
    let shares = [
        (YOU, "30.00", "0.00"),
        (arya, "0.00", "15.00"),
        (jon, "0.00", "15.00"),
    ];
    scene.seed("shares", "Pizza", day, "30.00", &shares);
    let dearer = [
        (YOU, "31.00", "11.00"),
        (arya, "0.00", "10.00"),
        (jon, "0.00", "10.00"),
    ];
    scene.seed("dearer", "Pizza", day, "31.00", &dearer);
    let people = [
        (YOU, "30.00", "10.00"),
        (arya, "0.00", "10.00"),
        (sam, "0.00", "10.00"),
    ];
    scene.seed("people", "Pizza", day, "30.00", &people);
    let direction = [
        (arya, "30.00", "10.00"),
        (YOU, "0.00", "10.00"),
        (jon, "0.00", "10.00"),
    ];
    scene.seed("direction", "Pizza", day, "30.00", &direction);

    let answer = scene
        .preview_one(scene.row("r", "-30.00", &["10.00", "10.00"]))
        .await;

    assert_eq!(
        ids(&answer),
        ["exact", "shares", "dearer", "direction", "people"]
    );
    let reasons: Vec<&Value> = answer["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| &s["reasons"])
        .collect();
    assert_eq!(
        reasons,
        [
            &json!([]),
            &json!([{ "kind": "shares" }]),
            &json!([{ "kind": "amount", "difference": "1.00" }]),
            &json!([{ "kind": "direction" }]),
            &json!([{ "kind": "people" }]),
        ]
    );
    assert_eq!(answer["preselected"], link_to("exact"));
}

/// The stub rates say 1 EUR = 0.85 GBP.
#[tokio::test]
async fn test_another_currency_is_converted_and_never_exact() {
    let scene = Scene::new(SplitProviderType::Splitwise);
    let paid = |cost| [(scene.friend(0), cost, "0.00"), (YOU, "0.00", cost)];
    let day = "2026-12-24";
    scene.seed_in("GBP", "gbp", "Payment", day, "42.50", &paid("42.50"));
    scene.seed_in(
        "GBP",
        "same digits",
        "Payment",
        day,
        "50.00",
        &paid("50.00"),
    );

    let answer = scene.preview_one(scene.row("r", "50.00", &["50.00"])).await;

    assert_eq!(ids(&answer), ["gbp"]);
    let suggestion = &answer["suggestions"][0];
    assert_eq!(suggestion["currency"], "GBP");
    assert_eq!(suggestion["cost"], "42.50");
    assert_eq!(suggestion["exact"], false);
    assert_eq!(
        suggestion["reasons"],
        json!([{ "kind": "currency", "converted": "50.00" }])
    );
    assert_eq!(answer["preselected"], Value::Null);
}

/// "Could not compare" is not "nothing there", so a new entry isn't picked.
#[tokio::test]
async fn test_an_expense_that_cannot_be_compared_is_counted() {
    let scene = Scene::new(SplitProviderType::Splitwise);
    let users = [(scene.friend(0), "47.00", "0.00"), (YOU, "0.00", "47.00")];
    scene.seed_in("CHF", "no rate", "Payment", "2026-12-24", "47.00", &users);
    scene.seed_payment("no cost", "Payment", "2026-12-24", "a lot");

    let answer = scene.preview_one(scene.row("r", "50.00", &["50.00"])).await;

    assert_eq!(ids(&answer), [""; 0]);
    assert_eq!(answer["not_compared"], 2);
    assert_eq!(answer["preselected"], Value::Null);
}

/// An expense another transaction has is not offered. The transaction that has it is told
/// so, and has nothing to pick.
#[tokio::test]
async fn test_a_linked_expense_is_not_offered_to_another_transaction() {
    for provider in BOTH {
        let mut scene = Scene::new(provider);
        let id = add_split(&scene.fx, "50.00", "-50.00");
        diesel::update(transactions::table.find(id))
            .set(transactions::date.eq(DAY.parse::<DateTime<Utc>>().unwrap()))
            .execute(&mut scene.fx.pool.get().unwrap())
            .unwrap();
        scene.seed_payment("taken", "Payment", "2026-12-24", "50.00");
        let mut own = scene.row("r", "50.00", &["50.00"]);
        own["transaction_id"] = json!(id);
        // Not linked yet: it is offered to the transaction itself too.
        let before = scene.preview_one(own.clone()).await;
        assert_eq!(before["preselected"], link_to("taken"));

        scene.fx.service.send_split(id).await.unwrap();
        assert_eq!(scene.fx.linked_expense_id(id).as_deref(), Some("taken"));
        scene.forget_reads();

        let other = scene.preview_one(scene.row("r", "50.00", &["50.00"])).await;
        assert_eq!(ids(&other), [""; 0]);
        assert_eq!(other["preselected"], create());
        let own = scene.preview_one(own).await;
        assert_eq!(own["status"], "linked");
        assert_eq!(own["linked_expense_id"], "taken");
        assert_eq!(own["preselected"], Value::Null);
    }
}

#[tokio::test]
async fn test_a_provider_that_cannot_be_read_is_never_no_match() {
    for provider in BOTH {
        let scene = Scene::new(provider);
        scene.seed_payment("exact", "Payment", "2026-12-24", "50.00");
        scene.fx.stub.fail_searches(Some("secret detail"));
        let row = scene.row("r", "50.00", &["50.00"]);

        let answer = scene.preview_one(row.clone()).await;

        assert_eq!(answer["status"], "unreachable");
        assert_eq!(answer["preselected"], Value::Null);
        assert!(answer.get("seen").is_none());
        let message = answer["message"].as_str().unwrap();
        assert!(message.contains("didn't answer"), "{message}");
        assert!(!message.contains("secret"), "{message}");

        // A failure isn't kept: the next look is a real one.
        scene.fx.stub.fail_searches(None);
        let answer = scene.preview_one(row).await;
        assert_eq!(answer["preselected"], link_to("exact"));
    }
}

/// Something a friend paid, with the whole bill known or only the user's own share.
#[tokio::test]
async fn test_something_someone_else_paid_is_matched_by_who_paid() {
    for provider in BOTH {
        let scene = Scene::new(provider);
        let arya = scene.friend(0);
        let users = [(YOU, "0.00", "20.00"), (arya, "50.00", "30.00")];
        scene.seed("bill", "Dinner", "2026-12-24", "50.00", &users);
        let mine = [(YOU, "50.00", "20.00"), (arya, "0.00", "30.00")];
        scene.seed("i paid", "Dinner", "2026-12-24", "50.00", &mine);

        let participants =
            expense_participants(&scene.fx, &[("0.00", "20.00"), ("50.00", "30.00")]);
        let whole = json!({
            "key": "r", "title": "Dinner", "amount": -20, "date": DAY,
            "paid_by_other": {
                "payer_person_id": scene.fx.person_ids[0], "currency": "EUR",
                "total_cost": 50, "expense_participants": participants,
            },
        });
        let answer = scene.preview_one(whole).await;
        assert_eq!(ids(&answer), ["bill", "i paid"], "{provider}");
        assert_eq!(answer["preselected"], link_to("bill"));
        assert_eq!(
            answer["suggestions"][1]["reasons"],
            json!([{ "kind": "direction" }])
        );

        let own_share = json!({
            "key": "r", "title": "Dinner", "amount": "-20.00", "date": DAY,
            "paid_by_other": { "payer_person_id": scene.fx.person_ids[0] },
        });
        let answer = scene.preview_one(own_share).await;
        assert_eq!(answer["preselected"], link_to("bill"), "{provider}");
    }
}

/// The user paid a part of the bill themselves (#374).
#[tokio::test]
async fn test_a_part_paid_bill_is_an_exact_match() {
    let scene = Scene::new(SplitProviderType::Splitwise);
    let shares = [("5.00", "20.00"), ("45.00", "30.00")];
    let users = [
        (YOU, shares[0].0, shares[0].1),
        (scene.friend(0), shares[1].0, shares[1].1),
    ];
    scene.seed("bill", "Dinner", "2026-12-24", "50.00", &users);

    let row = json!({
        "key": "r", "title": "Dinner", "amount": "-20.00", "date": DAY,
        "paid_by_other": {
            "payer_person_id": scene.fx.person_ids[0], "currency": "EUR", "total_cost": 50,
            "expense_participants": expense_participants(&scene.fx, &shares),
        },
    });
    let answer = scene.preview_one(row).await;

    assert_eq!(answer["suggestions"][0]["exact"], true);
    assert_eq!(answer["preselected"], link_to("bill"));
}

/// A preview must agree with the sync: what a push creates is an exact match afterwards.
#[tokio::test]
async fn test_what_a_sync_writes_is_an_exact_match() {
    for provider in BOTH {
        for (amount, stored, share) in [
            ("-100.01", "50.01", "50.01"),
            ("33.33", "-33.33", "33.33"),
            ("100.00", "-40.00", "40.00"),
        ] {
            let old = fixture(provider);
            let id = add_split(&old, amount, stored);
            old.service.send_split(id).await.unwrap();
            let scene = Scene::with(fixture_like(&old));
            let mut row = scene.row("r", amount, &[share]);
            row["date"] = json!("2026-12-01T12:00:00Z");
            let rows: Value = scene.post(&[row]).await.json();
            let answer = &rows["rows"][0]["providers"][0];
            assert_eq!(
                answer["suggestions"][0]["exact"], true,
                "{provider} {amount}: {answer:#}"
            );
            assert_eq!(answer["preselected"]["action"], "link");
        }
    }
}

/// A new user with the same friends and the same expenses on the provider, and no links yet.
fn fixture_like(old: &GroupFixture) -> GroupFixture {
    let fx = fixture(old.stub.provider_type());
    for mut expense in old.stub.expenses() {
        for user in &mut expense.users {
            if let Some(index) = old
                .member_external_ids
                .iter()
                .position(|id| *id == user.external_user_id)
            {
                user.external_user_id = fx.member_external_ids[index].clone();
            }
        }
        fx.stub.seed_expense(expense);
    }
    fx
}

/// An expense can't leave somebody out, so nothing can be picked. A payment can.
#[tokio::test]
async fn test_someone_who_is_not_connected_is_named() {
    let scene = Scene::with(setup_group_fixture(GroupFixtureOptions {
        unmapped_members: vec![1],
        ..Default::default()
    }));
    let unlinked = json!([scene.fx.person_ids[1]]);

    let expense = scene.row("expense", "-30.00", &["10.00", "10.00"]);
    let payment = scene.row("payment", "30.00", &["10.00", "20.00"]);
    let mut alone = scene.row("alone", "-30.00", &["10.00", "10.00"]);
    alone["splits"].as_array_mut().unwrap().remove(0);
    let rows = scene.preview(&[expense, payment, alone]).await;

    assert_eq!(rows[0]["not_connected"], unlinked);
    let blocked = &rows[0]["providers"][0];
    assert_eq!(blocked["status"], "blocked");
    assert_eq!(blocked["preselected"], Value::Null);
    let message = blocked["message"].as_str().unwrap();
    assert!(message.contains("Group Member 2"), "{message}");

    assert_eq!(rows[1]["not_connected"], unlinked);
    assert_eq!(rows[1]["providers"][0]["status"], "checked");
    assert_eq!(rows[1]["providers"][0]["preselected"], create());

    assert_eq!(rows[2]["not_connected"], unlinked);
    assert_eq!(rows[2]["providers"], json!([]));
}

/// One choice per provider, each with only its own people's part.
#[tokio::test]
async fn test_people_on_two_providers_get_an_answer_for_each() {
    let mut scene = Scene::new(SplitProviderType::Splitwise);
    let (service, splitpro, _, nikil) = with_splitpro_nikil(&scene.fx);
    scene.service = service;
    let nikil_id = {
        let mut conn = scene.fx.pool.get().unwrap();
        person_split_configs::table
            .filter(person_split_configs::person_id.eq(nikil))
            .select(person_split_configs::external_user_id)
            .first::<String>(&mut conn)
            .unwrap()
    };
    scene.seed_payment("arya", "Payment", "2026-12-24", "20.00");
    splitpro.fail_searches(Some("down"));
    let mut row = scene.row("r", "50.00", &["20.00"]);
    let split = json!({ "person_id": nikil, "amount": "30.00" });
    row["splits"].as_array_mut().unwrap().push(split);

    // One being down says nothing about the other.
    let rows = scene.preview(&[row.clone()]).await;
    let by_type = |rows: &[Value], name: &str| {
        let providers = rows[0]["providers"].as_array().unwrap();
        assert_eq!(providers.len(), 2);
        providers
            .iter()
            .find(|p| p["provider_type"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(by_type(&rows, "splitwise")["preselected"], link_to("arya"));
    assert_eq!(by_type(&rows, "splitpro")["status"], "unreachable");

    splitpro.fail_searches(None);
    let own_id = scene.fx.stub.expenses()[0].users[1]
        .external_user_id
        .clone();
    let users = [
        (nikil_id.as_str(), "30.00", "0.00"),
        (own_id.as_str(), "0.00", "30.00"),
    ];
    splitpro.seed_expense(expense(
        "EUR",
        "n",
        "Payment",
        "2026-12-24",
        "30.00",
        &users,
    ));
    let rows = scene.preview(&[row]).await;
    let theirs = by_type(&rows, "splitpro");
    assert_eq!(ids(&theirs), ["n"], "{theirs:#}");
    assert_eq!(theirs["preselected"], link_to("n"));
}

/// A whole import asks for each person once, and typing on asks for nothing.
#[tokio::test]
async fn test_an_import_reads_each_person_once() {
    let scene = Scene::new(SplitProviderType::Splitwise);
    let mut rows = Vec::new();
    for n in 0..500 {
        let amount = format!("-{}.00", 100 + n);
        let mut row = scene.row(&format!("r{n}"), &amount, &["10.00", "10.00"]);
        row["date"] = json!(format!("2026-12-{:02}T10:00:00Z", 1 + n % 28));
        if n % 2 == 0 {
            row["splits"].as_array_mut().unwrap().remove(0);
        }
        rows.push(row);
    }

    let answers = scene.preview(&rows).await;

    assert_eq!(answers.len(), 500);
    let keys: Vec<&str> = answers.iter().map(|r| r["key"].as_str().unwrap()).collect();
    let sent: Vec<&str> = rows.iter().map(|r| r["key"].as_str().unwrap()).collect();
    assert_eq!(keys, sent);
    assert_eq!(scene.fx.stub.searched_offsets().len(), 2);

    scene.preview(&rows[..10]).await;
    assert_eq!(scene.fx.stub.searched_offsets().len(), 2);

    // Days that were not read are read.
    let mut later = scene.row("later", "50.00", &["50.00"]);
    later["date"] = json!("2027-02-01T10:00:00Z");
    scene.preview(&[later]).await;
    assert_eq!(scene.fx.stub.searched_offsets().len(), 3);
}

/// Two rows, one expense: it belongs to one of them, and nothing says which.
#[tokio::test]
async fn test_one_expense_is_not_picked_for_two_rows() {
    let scene = Scene::new(SplitProviderType::Splitwise);
    scene.seed_payment("one", "Payment", "2026-12-24", "50.00");
    scene.seed_payment("free", "Payment", "2026-12-24", "80.00");

    let rows = scene
        .preview(&[
            scene.row("a", "50.00", &["50.00"]),
            scene.row("b", "50.00", &["50.00"]),
            scene.row("c", "80.00", &["80.00"]),
        ])
        .await;

    for row in &rows[..2] {
        assert_eq!(ids(&row["providers"][0]), ["one"]);
        assert_eq!(row["providers"][0]["preselected"], Value::Null);
    }
    assert_eq!(rows[2]["providers"][0]["preselected"], link_to("free"));
}

/// `seen` names what the user was shown: it holds while that does, and only then.
#[tokio::test]
async fn test_seen_changes_with_the_figures_and_the_suggestions() {
    let mut scene = Scene::new(SplitProviderType::Splitwise);
    scene.seed_payment("near", "Settle up", "2026-12-23", "49.97");
    let row = scene.row("r", "50.00", &["50.00"]);
    let seen = |answer: Value| answer["seen"].as_str().unwrap().to_string();
    let first = seen(scene.preview_one(row.clone()).await);

    let mut same = row.clone();
    same["key"] = json!("other key");
    same["title"] = json!("Settle up");
    same["amount"] = json!(50);
    same["date"] = json!("2026-12-24T07:00:00Z");
    assert_eq!(seen(scene.preview_one(same).await), first);

    let mut other_day = row.clone();
    other_day["date"] = json!("2026-12-25T18:30:00Z");
    assert_ne!(seen(scene.preview_one(other_day).await), first);
    let other_share = scene.row("r", "50.00", &["49.00"]);
    assert_ne!(seen(scene.preview_one(other_share).await), first);

    let mut changed = scene.fx.stub.expenses().remove(0);
    scene.fx.stub.take_expense("near");
    scene.forget_reads();
    let gone = seen(scene.preview_one(row.clone()).await);
    assert_ne!(gone, first);

    changed.description = "Renamed".to_string();
    scene.fx.stub.seed_expense(changed);
    scene.forget_reads();
    let renamed = seen(scene.preview_one(row).await);
    assert_ne!(renamed, first);
    assert_ne!(renamed, gone);
}

#[tokio::test]
async fn test_only_the_users_own_things_can_be_named() {
    let scene = Scene::new(SplitProviderType::Splitwise);
    let stranger = fixture(SplitProviderType::Splitwise);
    let row = scene.row("r", "50.00", &["50.00"]);

    let mut account = row.clone();
    account["account_id"] = json!(stranger.account_id);
    let mut person = row.clone();
    person["splits"][0]["person_id"] = json!(stranger.person_ids[0]);
    let mut transaction = row.clone();
    transaction["transaction_id"] = json!(add_split(&stranger, "50.00", "-50.00"));
    let payer = json!({
        "key": "r", "amount": "-20.00", "date": DAY,
        "paid_by_other": { "payer_person_id": stranger.person_ids[0] },
    });

    for theirs in [account, person, transaction, payer] {
        assert_status(&scene.post(&[theirs]).await, 404);
    }
    assert_eq!(scene.fx.stub.searched_offsets().len(), 0);
}

#[tokio::test]
async fn test_rows_a_save_would_refuse_are_refused() {
    let scene = Scene::new(SplitProviderType::Splitwise);
    let row = scene.row("r", "50.00", &["50.00"]);
    let change = |key: &str, value: Value| {
        let mut row = row.clone();
        row[key] = value;
        vec![row]
    };
    let twice = json!([row["splits"][0], row["splits"][0]]);
    let payer = json!({ "payer_person_id": scene.fx.person_ids[0] });
    let too_many: Vec<Value> = (0..1001)
        .map(|n| scene.row(&n.to_string(), "50.00", &["50.00"]))
        .collect();

    for rows in [
        vec![],
        too_many,
        vec![row.clone(), row.clone()],
        change("amount", json!("0")),
        change("amount", json!("50.001")),
        change("amount", json!("49.99")),
        change("splits", twice),
        change("account_id", Value::Null),
        change("paid_by_other", payer),
    ] {
        assert_status(&scene.post(&rows).await, 422);
    }
}
