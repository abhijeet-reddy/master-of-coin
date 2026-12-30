//! A person's balance here next to the one on Splitwise or SplitPro (#328).
//!
//! The first half goes through the endpoints with the stub provider. The second half checks
//! how the real providers read balances and expenses, against fakes on localhost that only
//! answer GET.

use super::*;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
};
use axum_test::{TestResponse, TestServer};
use master_of_coin_backend::models::api_key::{ApiKeyScopes, ScopePermission};
use master_of_coin_backend::services::split_provider::{
    CurrencyAmount, ExternalExpenseUser, SharedExpense, SplitProProvider, SplitwiseProvider,
};
use serde_json::Value;
use std::sync::Mutex;

const DATE: &str = "2026-12-01T12:00:00Z";
const BOTH: [SplitProviderType; 2] = [SplitProviderType::Splitwise, SplitProviderType::SplitPro];

struct Scene {
    fx: GroupFixture,
    server: TestServer,
    token: String,
}

impl Scene {
    async fn new(provider_type: SplitProviderType) -> Self {
        let fx = setup_group_fixture(GroupFixtureOptions {
            provider_type,
            member_count: 2,
            map_group: false,
            ..Default::default()
        });
        Self {
            server: create_test_server_with_split_sync(fx.service.clone()).await,
            token: fixture_token(&fx),
            fx,
        }
    }

    fn friend(&self) -> &str {
        &self.fx.member_external_ids[0]
    }

    /// A transaction split with the first person. `split` is signed like their balance.
    fn add(&self, title: &str, amount: &str, split: &str) -> Uuid {
        let person = &self.fx.person_ids[..1];
        let id = self
            .fx
            .add_transaction_with_group(title, amount, DATE, None, person);
        diesel::update(transaction_splits::table.filter(transaction_splits::transaction_id.eq(id)))
            .set(transaction_splits::amount.eq(dec(split)))
            .execute(&mut self.fx.pool.get().unwrap())
            .unwrap();
        id
    }

    fn skip_sync(&self, transaction_id: Uuid) {
        let rows =
            transaction_splits::table.filter(transaction_splits::transaction_id.eq(transaction_id));
        diesel::update(rows)
            .set(transaction_splits::sync_skipped.eq(true))
            .execute(&mut self.fx.pool.get().unwrap())
            .unwrap();
    }

    async fn add_synced(&self, title: &str, amount: &str, split: &str) -> Uuid {
        let id = self.add(title, amount, split);
        self.fx.service.sync_transaction(id).await.unwrap();
        id
    }

    /// An expense typed in on the provider. Each user is `(id, paid, owes)`.
    fn add_on_provider(&self, id: &str, title: &str, users: &[(&str, &str, &str)]) {
        self.fx.stub.seed_expense(ExternalExpenseDetail {
            external_expense_id: id.to_string(),
            description: title.to_string(),
            cost: "0.00".to_string(),
            currency_code: "EUR".to_string(),
            date: DATE.to_string(),
            users: users
                .iter()
                .map(|(id, paid, owed)| ExternalExpenseUser {
                    external_user_id: id.to_string(),
                    first_name: "Someone".to_string(),
                    last_name: String::new(),
                    paid_share: paid.to_string(),
                    owed_share: owed.to_string(),
                })
                .collect(),
            provider_type: self.fx.stub.provider_type(),
        });
    }

    fn says(&self, amounts: &[(&str, &str)]) {
        self.fx.stub.set_balance(self.friend(), amounts);
    }

    async fn get(&self, path: &str) -> TestResponse {
        get_authenticated(&self.server, &format!("/api/v1{path}"), &self.token).await
    }

    async fn check(&self) -> Value {
        let path = format!("/people/{}/balance-check", self.fx.person_ids[0]);
        let response = self.get(&path).await;
        assert_status(&response, 200);
        response.json()
    }
}

/// `(currency, here, on the provider, difference)`.
fn balances(check: &Value) -> Vec<[Option<&str>; 4]> {
    let currencies = check["currencies"].as_array().unwrap();
    currencies
        .iter()
        .map(|c| {
            [
                c["currency"].as_str(),
                c["balance"].as_str(),
                c["provider_balance"].as_str(),
                c["difference"].as_str(),
            ]
        })
        .collect()
}

/// `(title, kind, cause, here, on the provider)` of a currency's reasons, by title.
fn reasons(currency: &Value) -> Vec<[&str; 5]> {
    let text = |v: &'_ Value| -> String { v.as_str().unwrap_or("-").to_string() };
    let mut rows: Vec<[&str; 5]> = currency["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let of = |key: &str| r[key].as_str().unwrap_or("-");
            [
                of("title"),
                of("kind"),
                of("cause"),
                of("amount"),
                of("provider_amount"),
            ]
        })
        .collect();
    rows.sort();
    // Every reason says its part of the difference, and with the rest they add up to it.
    let sum: BigDecimal = currency["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| dec(&text(&r["difference"])))
        .sum();
    assert_eq!(
        sum + dec(&text(&currency["unexplained"])),
        dec(&text(&currency["difference"]))
    );
    rows
}

/// What a sync writes changes both balances by the same amount: an expense, a repayment to
/// the user, and a repayment by the user.
#[tokio::test]
async fn test_balances_agree_after_a_sync_and_repayments_count_the_right_way() {
    for provider_type in BOTH {
        let scene = Scene::new(provider_type).await;
        scene.add_synced("Dinner", "-60.00", "30.00").await;
        scene.add_synced("Paid me back", "20.00", "-20.00").await;
        scene.says(&[("EUR", "10.00")]);

        let check = scene.check().await;

        assert_eq!(check["matches"], true, "{check:#}");
        assert_eq!(check["unavailable"], Value::Null);
        assert_eq!(
            balances(&check),
            [[Some("EUR"), Some("10.00"), Some("10.00"), Some("0.00")]]
        );
        assert_eq!(reasons(&check["currencies"][0]), [[""; 5]; 0]);
        assert_eq!(check["currencies"][0]["unexplained"], "0.00");
    }
}

/// A payment the friend entered lowers what they owe; one the user made raises it.
#[tokio::test]
async fn test_repayments_only_on_the_provider_explain_the_difference() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    let friend = scene.friend().to_string();
    scene.add_synced("Dinner", "-60.00", "30.00").await;
    scene.add_on_provider(
        "p1",
        "They paid",
        &[(&friend, "25.00", "0.00"), ("900001", "0.00", "25.00")],
    );
    scene.add_on_provider(
        "p2",
        "I paid",
        &[("900001", "4.00", "0.00"), (&friend, "0.00", "4.00")],
    );
    scene.says(&[("EUR", "9.00")]);

    let check = scene.check().await;

    assert_eq!(check["matches"], false);
    assert_eq!(
        balances(&check),
        [[Some("EUR"), Some("30.00"), Some("9.00"), Some("21.00")]]
    );
    assert_eq!(
        reasons(&check["currencies"][0]),
        [
            ["I paid", "only_on_provider", "-", "-", "4.00"],
            ["They paid", "only_on_provider", "-", "-", "-25.00"],
        ]
    );
    assert_eq!(check["currencies"][0]["unexplained"], "0.00");
}

#[tokio::test]
async fn test_balances_are_compared_per_currency_without_converting() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    scene.add_synced("Dinner", "-60.00", "30.00").await;
    let usd = {
        let mut conn = scene.fx.pool.get().unwrap();
        AccountFactory::new(scene.fx.user_id)
            .name("Dollars")
            .currency(CurrencyCode::Usd)
            .build(&mut conn)
    };
    let taxi = scene.add("Taxi", "-10.00", "5.00");
    diesel::update(transactions::table.find(taxi))
        .set(transactions::account_id.eq(usd.id))
        .execute(&mut scene.fx.pool.get().unwrap())
        .unwrap();
    scene.fx.service.sync_transaction(taxi).await.unwrap();
    // A currency only the provider has, also one with no accounts here, is listed too.
    scene.says(&[("USD", "7.5"), ("EUR", "30.0"), ("THB", "-100.0")]);

    let check = scene.check().await;

    assert_eq!(check["matches"], false);
    assert_eq!(
        balances(&check),
        [
            [Some("EUR"), Some("30.00"), Some("30.00"), Some("0.00")],
            [Some("THB"), Some("0.00"), Some("-100.00"), Some("100.00")],
            [Some("USD"), Some("5.00"), Some("7.50"), Some("-2.50")],
        ]
    );
    // No single expense accounts for these, and the check says so.
    assert_eq!(check["currencies"][1]["unexplained"], "100.00");
    assert_eq!(check["currencies"][2]["unexplained"], "-2.50");
}

/// "Not known" is never shown as 0, and what went wrong is said in words.
#[tokio::test]
async fn test_a_missing_balance_is_not_available_rather_than_zero() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    scene.add_synced("Dinner", "-60.00", "30.00").await;

    let check = scene.check().await;
    let why = check["unavailable"].as_str().unwrap();
    assert!(why.contains("no balance for this friend"), "{why}");
    assert_eq!(check["matches"], Value::Null);
    assert_eq!(
        balances(&check),
        [[Some("EUR"), Some("30.00"), None, None]],
        "the balance here is still shown"
    );

    scene.fx.stub.fail_balances(Some("HTTP 500: <html>secret"));
    let check = scene.check().await;
    let why = check["unavailable"].as_str().unwrap();
    assert_eq!(why, "Splitwise didn't answer as expected. Try again later.");
    assert_eq!(balances(&check), [[Some("EUR"), Some("30.00"), None, None]]);

    scene.fx.stub.fail_balances(None);
    scene.says(&[("EUR", "30.00")]);
    diesel::update(split_providers::table.find(scene.fx.provider_id))
        .set(split_providers::is_active.eq(false))
        .execute(&mut scene.fx.pool.get().unwrap())
        .unwrap();
    let check = scene.check().await;
    let why = check["unavailable"].as_str().unwrap();
    assert!(why.contains("Reconnect it in Settings"), "{why}");
}

/// Someone the provider says is settled has a balance of 0, which is not "not available".
#[tokio::test]
async fn test_a_settled_friend_is_compared() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    scene.says(&[]);
    let check = scene.check().await;
    assert_eq!(check["matches"], true);
    assert_eq!(check["unavailable"], Value::Null);
    assert_eq!(check["currencies"], json!([]));

    scene.add("Dinner", "-60.00", "30.00");
    let check = scene.check().await;
    assert_eq!(check["matches"], false);
    assert_eq!(
        balances(&check),
        [[Some("EUR"), Some("30.00"), Some("0.00"), Some("30.00")]]
    );
}

#[tokio::test]
async fn test_every_reason_for_a_difference_is_named() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    let friend = scene.friend().to_string();
    let stub = &scene.fx.stub;

    // Only here.
    let skipped = scene.add("Skipped", "-2.00", "1.00");
    scene.skip_sync(skipped);
    scene.add("Never sent", "-4.00", "2.00");
    let failed = scene.add("Failed", "-8.00", "4.00");
    stub.fail_creates(Some("no thanks"));
    let _ = scene.fx.service.sync_transaction(failed).await;
    stub.fail_creates(None);
    let gone = scene.add_synced("Deleted there", "-16.00", "8.00").await;
    stub.take_expense(&scene.fx.linked_expense_id(gone).unwrap());

    // Linked, but not the same.
    let changed = scene.add_synced("Changed there", "-32.00", "16.00").await;
    let changed_id = scene.fx.linked_expense_id(changed).unwrap();
    stub.take_expense(&changed_id);
    scene.add_on_provider(
        &changed_id,
        "Changed there",
        &[("900001", "32.00", "15.00"), (&friend, "0.00", "17.00")],
    );
    let taken_off = scene.add_synced("Not on it there", "-64.00", "32.00").await;
    let taken_off_id = scene.fx.linked_expense_id(taken_off).unwrap();
    stub.take_expense(&taken_off_id);
    scene.add_on_provider(
        &taken_off_id,
        "Not on it there",
        &[("900001", "64.00", "32.00"), ("77", "0.00", "32.00")],
    );
    let other_person = scene.fx.add_transaction_with_group(
        "Split with someone else here",
        "-128.00",
        DATE,
        None,
        &scene.fx.person_ids[1..],
    );
    scene.add_on_provider(
        "x1",
        "Theirs",
        &[("900001", "128.00", "64.00"), (&friend, "0.00", "64.00")],
    );
    scene
        .fx
        .link_split_to_expense(scene.fx.person_ids[1], other_person, "x1");

    // Only there.
    scene.add_on_provider(
        "x2",
        "Typed in there",
        &[(&friend, "256.00", "128.00"), ("900001", "0.00", "128.00")],
    );
    let trashed = scene.add_synced("In the trash", "-512.00", "256.00").await;
    stub.fail_deletes(Some("not now"));
    let _ = soft_delete(&scene.fx, trashed).await;

    // Same on both sides, or nothing to do with the two of them.
    scene.add_synced("Agrees", "-2.00", "1.00").await;
    scene.add_on_provider(
        "x3",
        "Someone else paid",
        &[
            ("77", "30.00", "10.00"),
            ("900001", "0.00", "10.00"),
            (&friend, "0.00", "10.00"),
        ],
    );
    // 17 + 64 - 128 + 256 + 1, and 3 that no expense accounts for.
    scene.says(&[("EUR", "213.00")]);

    let check = scene.check().await;

    let eur = &check["currencies"][0];
    assert_eq!(
        reasons(eur),
        [
            ["Changed there", "amounts_differ", "-", "16.00", "17.00"],
            ["Deleted there", "only_here", "expense_deleted", "8.00", "-"],
            ["Failed", "only_here", "sync_failed", "4.00", "-"],
            [
                "In the trash",
                "only_on_provider",
                "not_removed",
                "-",
                "256.00"
            ],
            ["Never sent", "only_here", "not_synced", "2.00", "-"],
            ["Not on it there", "amounts_differ", "-", "32.00", "0.00"],
            ["Skipped", "only_here", "sync_skipped", "1.00", "-"],
            [
                "Split with someone else here",
                "amounts_differ",
                "not_split_with_them",
                "-",
                "64.00"
            ],
            ["Typed in there", "only_on_provider", "-", "-", "-128.00"],
        ]
    );
    assert_eq!(
        balances(&check),
        [[Some("EUR"), Some("64.00"), Some("213.00"), Some("-149.00")]]
    );
    assert_eq!(eur["unexplained"], "-3.00");

    let reason = |title: &str| {
        let all = eur["reasons"].as_array().unwrap();
        all.iter().find(|r| r["title"] == title).unwrap().clone()
    };
    let error = reason("Failed")["error"].as_str().unwrap().to_string();
    assert!(error.contains("no thanks"), "{error}");
    // A skipped split is expected, so it carries no error.
    assert_eq!(reason("Skipped").get("error"), None);
    assert_eq!(reason("Skipped")["transaction_id"], json!(skipped));
    assert_eq!(
        reason("Typed in there")["expense_url"],
        "https://www.splitwise.com/expenses/x2"
    );
}

/// Differences that cancel out leave the balances equal, and are still listed.
#[tokio::test]
async fn test_differences_that_cancel_out_are_still_listed() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    let friend = scene.friend().to_string();
    scene.add_synced("Dinner", "-60.00", "30.00").await;
    let settled = scene.add("Settled", "30.00", "-30.00");
    scene.skip_sync(settled);
    scene.add_on_provider(
        "p1",
        "Payment",
        &[(&friend, "30.00", "0.00"), ("900001", "0.00", "30.00")],
    );
    scene.says(&[]);

    let check = scene.check().await;

    assert_eq!(check["matches"], true);
    assert_eq!(
        reasons(&check["currencies"][0]),
        [
            ["Payment", "only_on_provider", "-", "-", "-30.00"],
            ["Settled", "only_here", "sync_skipped", "-30.00", "-"],
        ]
    );
}

#[tokio::test]
async fn test_a_linked_pair_in_two_currencies_counts_in_both() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    let friend = scene.friend().to_string();
    let dinner = scene.add_synced("Dinner", "-60.00", "30.00").await;
    let id = scene.fx.linked_expense_id(dinner).unwrap();
    scene.fx.stub.take_expense(&id);
    scene.fx.stub.seed_expense(ExternalExpenseDetail {
        external_expense_id: id,
        description: "Dinner".to_string(),
        cost: "60.00".to_string(),
        currency_code: "USD".to_string(),
        date: DATE.to_string(),
        users: [("900001", "60.00"), (friend.as_str(), "0.00")]
            .map(|(id, paid)| ExternalExpenseUser {
                external_user_id: id.to_string(),
                first_name: String::new(),
                last_name: String::new(),
                paid_share: paid.to_string(),
                owed_share: "30.00".to_string(),
            })
            .to_vec(),
        provider_type: SplitProviderType::Splitwise,
    });
    scene.says(&[("USD", "30.00")]);

    let check = scene.check().await;

    let [eur, usd] = [0, 1].map(|i| reasons(&check["currencies"][i]));
    let cause = "different_currency";
    assert_eq!(eur, [["Dinner", "amounts_differ", cause, "30.00", "-"]]);
    assert_eq!(usd, [["Dinner", "amounts_differ", cause, "-", "30.00"]]);
}

/// The balances are worth showing even when the expenses can't be read.
#[tokio::test]
async fn test_balances_are_kept_when_the_reasons_cannot_be_read() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    scene.add("Dinner", "-60.00", "30.00");
    scene.says(&[("EUR", "12.00")]);
    scene.fx.stub.fail_searches(Some("down"));

    let check = scene.check().await;

    assert_eq!(check["matches"], false);
    assert_eq!(
        balances(&check),
        [[Some("EUR"), Some("30.00"), Some("12.00"), Some("18.00")]]
    );
    assert!(check["reasons_unavailable"].is_string(), "{check:#}");
    assert_eq!(check["currencies"][0].get("reasons"), None);
}

/// Neither endpoint writes, there or here.
#[tokio::test]
async fn test_a_balance_check_only_reads() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    let dinner = scene.add_synced("Dinner", "-60.00", "30.00").await;
    scene.add("Never sent", "-4.00", "2.00");
    scene.says(&[("EUR", "1.00")]);
    let stub = &scene.fx.stub;
    let state = || {
        let records: Vec<_> = sync_records(&scene.fx, dinner)
            .into_iter()
            .map(|r| (r.id, r.updated_at, r.sync_status))
            .collect();
        (
            stub.expense_ids(),
            stub.created_count(),
            stub.updated_expense_ids(),
            stub.deleted_expense_ids(),
            records,
        )
    };
    let before = state();

    scene.check().await;
    assert_status(&scene.get("/people/balance-checks").await, 200);

    assert_eq!(state(), before);
}

/// The list covers everyone who is linked, and one missing balance doesn't hide the others.
#[tokio::test]
async fn test_the_list_compares_every_linked_person() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    {
        let mut conn = scene.fx.pool.get().unwrap();
        PersonFactory::new(scene.fx.user_id)
            .name("Not linked")
            .build(&mut conn);
    }
    scene.add("Dinner", "-60.00", "30.00");
    scene.says(&[("EUR", "12.00")]);

    let response = scene.get("/people/balance-checks").await;
    assert_status(&response, 200);
    let list: Vec<Value> = response.json();

    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["person_name"], "Group Member 1");
    assert_eq!(list[0]["matches"], false);
    assert_eq!(
        balances(&list[0]),
        [[Some("EUR"), Some("30.00"), Some("12.00"), Some("18.00")]]
    );
    assert_eq!(list[0]["currencies"][0].get("reasons"), None);
    assert_eq!(list[1]["matches"], Value::Null);
    assert!(list[1]["unavailable"].is_string());
}

#[tokio::test]
async fn test_a_balance_check_is_refused_for_an_unlinked_or_foreign_person() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    let other = Scene::new(SplitProviderType::Splitwise).await;
    let foreign = format!("/people/{}/balance-check", other.fx.person_ids[0]);
    assert_status(&scene.get(&foreign).await, 403);

    let person = scene.fx.person_ids[0];
    diesel::delete(person_split_configs::table.filter(person_split_configs::person_id.eq(person)))
        .execute(&mut scene.fx.pool.get().unwrap())
        .unwrap();
    let unlinked = format!("/people/{person}/balance-check");
    assert_status(&scene.get(&unlinked).await, 404);
}

/// The reasons name transactions, so an API key needs to be allowed to read those too.
#[tokio::test]
async fn test_the_reasons_need_a_key_that_reads_transactions() {
    let scene = Scene::new(SplitProviderType::Splitwise).await;
    scene.says(&[]);
    let detail = format!("/people/{}/balance-check", scene.fx.person_ids[0]);
    let read = || vec![ScopePermission::Read];
    for (transactions, expected) in [(vec![], 403), (read(), 200)] {
        let request = json!({
            "name": format!("Balance key {expected}"),
            "scopes": ApiKeyScopes { people: read(), transactions, ..Default::default() },
        });
        let created =
            post_authenticated(&scene.server, "/api/v1/api-keys", &scene.token, &request).await;
        assert_status(&created, 201);
        let key = created.json::<Value>()["key"].as_str().unwrap().to_string();
        let get = async |path: &str| {
            let response = get_authenticated(&scene.server, &format!("/api/v1{path}"), &key).await;
            response.status_code().as_u16()
        };
        assert_eq!(get("/people/balance-checks").await, 200);
        assert_eq!(get(&detail).await, expected);
    }
}

// ============================================================================
// Reading the real providers
// ============================================================================

type Params = Query<HashMap<String, String>>;

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base_url
}

fn amounts(balance: &[CurrencyAmount]) -> Vec<(&str, BigDecimal)> {
    balance
        .iter()
        .map(|b| (b.currency_code.as_str(), b.amount.clone()))
        .collect()
}

fn summary(expenses: &[SharedExpense]) -> Vec<(&str, BigDecimal)> {
    expenses
        .iter()
        .map(|e| (e.external_expense_id.as_str(), e.amount.clone()))
        .collect()
}

#[derive(Default)]
struct FakeSplitwise {
    expenses: Vec<Value>,
    /// The offsets asked for.
    pages: Mutex<Vec<usize>>,
}

impl FakeSplitwise {
    /// Three friends: one with no last name, one settled, and one the list leaves out.
    async fn friends() -> Json<Value> {
        Json(json!({ "friends": [
            { "id": 1, "first_name": "Mononym", "last_name": null, "email": null, "balance": [
                { "currency_code": "EUR", "amount": "-12.5" },
                { "currency_code": "INR", "amount": "300.0" },
            ]},
            { "id": 2, "first_name": "Settled", "last_name": "Up", "balance": [] },
        ]}))
    }

    async fn friend(Path(id): Path<i64>) -> Result<Json<Value>, StatusCode> {
        if id != 3 {
            return Err(StatusCode::NOT_FOUND);
        }
        let balance = json!([{ "currency_code": "EUR", "amount": "7.0" }]);
        Ok(Json(
            json!({ "friend": { "id": 3, "first_name": "Unlisted", "balance": balance } }),
        ))
    }

    /// Sends at most 100 expenses at a time, however many are asked for.
    async fn expenses(State(this): State<Arc<Self>>, Query(q): Params) -> Json<Value> {
        assert_eq!(q["friend_id"], "2");
        let offset: usize = q["offset"].parse().unwrap();
        this.pages.lock().unwrap().push(offset);
        let page: Vec<&Value> = this.expenses.iter().skip(offset).take(100).collect();
        Json(json!({ "expenses": page }))
    }

    async fn one(State(this): State<Arc<Self>>, Path(id): Path<i64>) -> Json<Value> {
        let expense = this.expenses.iter().find(|e| e["id"] == id).unwrap();
        Json(json!({ "expense": expense }))
    }

    async fn provider(self: &Arc<Self>) -> (SplitwiseProvider, Value) {
        let app = Router::new()
            .route("/get_friends", get(Self::friends))
            .route("/get_friend/:id", get(Self::friend))
            .route("/get_expenses", get(Self::expenses))
            .route("/get_expense/:id", get(Self::one))
            .with_state(self.clone());
        (
            SplitwiseProvider::with_base_url(serve(app).await),
            json!({ "access_token": "fake", "splitwise_user_id": 9 }),
        )
    }
}

fn splitwise_expense(id: i64, shares: &[(i64, &str, &str)]) -> Value {
    let users: Vec<Value> = shares
        .iter()
        .map(|(id, paid, owed)| {
            json!({ "user": { "id": id }, "user_id": id, "paid_share": paid, "owed_share": owed })
        })
        .collect();
    json!({
        "id": id, "description": "Something", "currency_code": "EUR", "date": DATE,
        "cost": "1.0", "deleted_at": null, "users": users, "repayments": [],
    })
}

#[tokio::test]
async fn test_splitwise_balances_include_people_the_friends_list_leaves_out() {
    let (splitwise, credentials) = Arc::new(FakeSplitwise::default()).provider().await;
    let ids = ["1", "2", "3", "4"].map(str::to_string);

    let balances = splitwise
        .get_friend_balances(&credentials, &ids)
        .await
        .unwrap();

    assert_eq!(
        amounts(&balances["1"]),
        [("EUR", dec("-12.5")), ("INR", dec("300"))]
    );
    assert_eq!(amounts(&balances["2"]), [], "settled is known");
    assert_eq!(amounts(&balances["3"]), [("EUR", dec("7"))]);
    assert!(!balances.contains_key("4"), "unknown is not settled");
}

#[tokio::test]
async fn test_splitwise_expenses_say_who_owes_whom() {
    let mut several = splitwise_expense(15, &[(9, "50", "30"), (2, "10", "30"), (5, "30", "30")]);
    several["repayments"] = json!([{ "from": 2, "to": 9, "amount": "20.0" }]);
    let mut deleted = splitwise_expense(16, &[(9, "10", "5"), (2, "0", "5")]);
    deleted["deleted_at"] = json!(DATE);
    let fake = Arc::new(FakeSplitwise {
        expenses: vec![
            splitwise_expense(11, &[(9, "30.0", "18.0"), (2, "0.0", "12.0")]),
            splitwise_expense(12, &[(9, "0.0", "8.0"), (2, "30.0", "22.0")]),
            // A payment from the friend, then one from the user.
            splitwise_expense(13, &[(2, "4.0", "0.0"), (9, "0.0", "4.0")]),
            splitwise_expense(14, &[(9, "3.0", "0.0"), (2, "0.0", "3.0")]),
            several,
            deleted,
            splitwise_expense(17, &[(5, "30", "10"), (9, "0", "10"), (2, "0", "10")]),
        ],
        ..Default::default()
    });
    let (splitwise, credentials) = fake.provider().await;

    let shared = splitwise
        .get_shared_expenses(&credentials, "2")
        .await
        .unwrap();

    let expected = [
        ("11", dec("12")),
        ("12", dec("-8")),
        ("13", dec("-4")),
        ("14", dec("3")),
        ("15", dec("20")),
        ("17", dec("0")),
    ];
    assert_eq!(summary(&shared), expected);
    let one = splitwise.get_shared_expense(&credentials, "13", "2").await;
    assert_eq!(one.unwrap().unwrap().amount, dec("-4"));
    let gone = splitwise.get_shared_expense(&credentials, "16", "2").await;
    assert_eq!(gone.unwrap(), None);
}

#[tokio::test]
async fn test_splitwise_expenses_are_read_to_the_last_page() {
    let fake = Arc::new(FakeSplitwise {
        expenses: (1..=250)
            .map(|id| splitwise_expense(id, &[(9, "2", "1"), (2, "0", "1")]))
            .collect(),
        ..Default::default()
    });
    let (splitwise, credentials) = fake.provider().await;

    let shared = splitwise
        .get_shared_expenses(&credentials, "2")
        .await
        .unwrap();

    assert_eq!(shared.len(), 250);
    assert_eq!(*fake.pages.lock().unwrap(), [0, 100, 200, 250]);
}

/// SplitPro over tRPC: cents, as numbers or as text.
async fn splitpro_answer(Path(procedure): Path<String>, Query(q): Params) -> Json<Value> {
    let input: Value = serde_json::from_str(&q["input"]).unwrap();
    let friend = input["json"]["friendId"].as_i64();
    let expense = |id: &str, paid_by: i64, mine: Value, theirs: Value| {
        json!({
            "id": id, "name": "Something", "amount": "3000", "currency": "EUR",
            "paidBy": paid_by, "expenseDate": DATE, "deletedAt": null, "deletedBy": null,
            "expenseParticipants": [
                { "userId": 9, "amount": mine }, { "userId": 1, "amount": theirs },
            ],
        })
    };
    let answer = match (procedure.as_str(), friend) {
        ("user.getBalancesWithFriend", Some(1)) => json!([
            { "friendId": 1, "currency": "EUR", "amount": "1250", "groupId": null },
            { "friendId": 1, "currency": "EUR", "amount": -250, "groupId": 4 },
            { "friendId": 1, "currency": "USD", "amount": "-99", "groupId": null },
        ]),
        ("user.getBalancesWithFriend", _) => json!([]),
        ("user.getFriends", _) => json!([{ "id": 1 }, { "id": 2 }]),
        ("expense.getExpensesWithFriend", Some(1)) => json!([
            expense("a", 9, json!("1200"), json!("-1200")),
            expense("b", 1, json!(-800), json!(800)),
            expense("c", 5, json!("-10"), json!("-10")),
        ]),
        ("expense.getExpenseDetails", _) => Value::Null,
        other => panic!("unexpected call: {other:?}"),
    };
    Json(json!({ "result": { "data": { "json": answer } } }))
}

#[tokio::test]
async fn test_splitpro_balances_and_expenses_are_read() {
    let app = Router::new().route("/api/trpc/:procedure", get(splitpro_answer));
    let credentials = json!({
        "base_url": serve(app).await, "session_token": "fake", "splitpro_user_id": 9,
    });
    let splitpro = SplitProProvider::new(reqwest::Client::new());
    let ids = ["1", "2", "3"].map(str::to_string);

    let balances = splitpro
        .get_friend_balances(&credentials, &ids)
        .await
        .unwrap();
    assert_eq!(
        amounts(&balances["1"]),
        [("EUR", dec("10")), ("USD", dec("-0.99"))],
        "groups are added up per currency"
    );
    assert_eq!(amounts(&balances["2"]), [], "a listed friend is settled");
    assert!(!balances.contains_key("3"), "an unknown id is not settled");

    let shared = splitpro
        .get_shared_expenses(&credentials, "1")
        .await
        .unwrap();
    let expected = [("a", dec("12")), ("b", dec("-8")), ("c", dec("0"))];
    assert_eq!(summary(&shared), expected);
    let gone = splitpro.get_shared_expense(&credentials, "z", "1").await;
    assert_eq!(gone.unwrap(), None);
}
