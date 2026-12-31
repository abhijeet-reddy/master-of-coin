//! What a sync writes, a drift check calls synced, whoever paid (#327).
//!
//! Each transaction is pushed through the sync service and then checked against the same
//! stub provider, so the two can never disagree about who owes whom.

use super::*;
use axum::{
    Json, Router,
    extract::{Query, State},
    routing::get,
};
use master_of_coin_backend::models::bulk_sync::BulkSyncReport;
use master_of_coin_backend::models::drift_detection::{DriftReport, DriftedItem};
use master_of_coin_backend::services::drift_detection_service::detect_drift;
use master_of_coin_backend::services::split_provider::SplitwiseProvider;
use serde_json::Value;
use std::sync::Mutex;

pub(super) const BOTH: [SplitProviderType; 2] =
    [SplitProviderType::Splitwise, SplitProviderType::SplitPro];
pub(super) const DATE: &str = "2026-12-01T12:00:00Z";

pub(super) fn fixture(provider_type: SplitProviderType) -> GroupFixture {
    setup_group_fixture(GroupFixtureOptions {
        provider_type,
        ..Default::default()
    })
}

/// A transaction split with the first member, whose share is written as given.
pub(super) fn add_split(fx: &GroupFixture, amount: &str, split: &str) -> Uuid {
    let id = fx.add_transaction_with_group("Dinner", amount, DATE, None, &fx.person_ids[..1]);
    diesel::update(transaction_splits::table.filter(transaction_splits::transaction_id.eq(id)))
        .set(transaction_splits::amount.eq(dec(split)))
        .execute(&mut fx.pool.get().unwrap())
        .unwrap();
    id
}

pub(super) async fn add_debt(
    fx: &GroupFixture,
    amount: f64,
    total_cost: f64,
    shares: Option<&[(&str, &str)]>,
) -> Uuid {
    debt_transaction_service::create_debt_transaction(
        &fx.pool,
        fx.user_id,
        CreateDebtTransactionRequest {
            payer_person_id: fx.person_ids[0],
            currency: Some(CurrencyCode::Eur),
            category_id: None,
            title: "Dinner".to_string(),
            amount,
            date: DATE.parse().unwrap(),
            notes: None,
            total_cost: Some(total_cost),
            expense_participants: shares.map(|shares| expense_participants(fx, shares)),
            parts: None,
            split_links: Vec::new(),
        },
    )
    .await
    .unwrap()
    .id
}

pub(super) async fn check(fx: &GroupFixture) -> DriftReport {
    check_with(fx, vec![fx.stub.clone()]).await
}

pub(super) async fn check_with(
    fx: &GroupFixture,
    providers: Vec<Arc<dyn SplitProviderImpl>>,
) -> DriftReport {
    let providers = providers
        .into_iter()
        .map(|provider| (provider.provider_type(), provider))
        .collect();
    let day = |text: &str| text.parse::<DateTime<Utc>>().unwrap();
    let (from, to) = (day("2026-11-01T00:00:00Z"), day("2026-12-31T00:00:00Z"));
    detect_drift(&fx.pool, &providers, fx.user_id, from, to)
        .await
        .unwrap()
}

/// Synced, drifted, missing on the provider, missing here.
pub(super) fn counts(report: &DriftReport) -> [i64; 4] {
    let s = &report.summary;
    [
        s.synced,
        s.drifted,
        s.missing_on_external,
        s.missing_on_local,
    ]
}

/// Change the only expense behind MOC's back, then check.
async fn check_after(
    fx: &GroupFixture,
    change: impl FnOnce(&mut ExternalExpenseDetail),
) -> DriftedItem {
    let mut expense = fx.stub.expenses().remove(0);
    fx.stub.take_expense(&expense.external_expense_id);
    change(&mut expense);
    fx.stub.seed_expense(expense);
    let mut report = check(fx).await;
    assert_eq!(counts(&report), [0, 1, 0, 0]);
    report.drifted.remove(0)
}

pub(super) fn set_shares(expense: &mut ExternalExpenseDetail, user: &str, paid: &str, owed: &str) {
    let user = expense
        .users
        .iter_mut()
        .find(|u| u.external_user_id == user)
        .unwrap();
    user.paid_share = paid.to_string();
    user.owed_share = owed.to_string();
}

/// `(user, paid, owes)` as the report shows this side.
fn local_shares(item: &DriftedItem) -> Vec<(&str, &str, &str)> {
    item.local_splits
        .iter()
        .map(|s| {
            (
                s.external_user_id.as_str(),
                s.paid_share.as_deref().unwrap(),
                s.owed_share.as_str(),
            )
        })
        .collect()
}

#[tokio::test]
async fn test_a_synced_expense_or_repayment_is_not_drifted() {
    for provider in BOTH {
        for (amount, split) in [
            ("-100.00", "50.00"),
            ("-100.01", "50.01"),
            ("-100.00", "100.00"),
            ("100.00", "-100.00"),
            ("33.33", "-33.33"),
        ] {
            let fx = fixture(provider);
            let id = add_split(&fx, amount, split);
            fx.service.send_split(id).await.unwrap();

            let report = check(&fx).await;

            assert_eq!(counts(&report), [1, 0, 0, 0], "{provider} {amount}");
            // The sync's own comparison says the same.
            let again = fx.service.send_split(id).await.unwrap();
            assert_eq!(again["status"], "synced", "{provider} {amount}");
        }
    }
}

#[tokio::test]
async fn test_a_synced_debt_transaction_is_not_drifted() {
    let halves = [("0.00", "50.00"), ("100.01", "50.01")];
    let thirds = [("0.00", "33.33"), ("100.00", "33.34"), ("0.00", "33.33")];
    let cases = [
        (-50.0, 100.01, Some(&halves[..])),
        (-33.33, 100.0, Some(&thirds[..])),
        (-50.0, 50.0, None),
    ];
    for provider in BOTH {
        for (amount, total, shares) in cases {
            let fx = fixture(provider);
            let id = add_debt(&fx, amount, total, shares).await;
            fx.service.send_split(id).await.unwrap();

            assert_eq!(
                counts(&check(&fx).await),
                [1, 0, 0, 0],
                "{provider} {amount}"
            );
            let again = fx.service.send_split(id).await.unwrap();
            assert_eq!(again["status"], "synced", "{provider} {amount}");
        }
    }
}

#[tokio::test]
async fn test_two_payers_on_a_synced_debt_transaction_are_not_drift() {
    let fx = fixture(SplitProviderType::Splitwise);
    let shares = [("0.00", "30.00"), ("10.00", "25.00"), ("80.00", "35.00")];
    let id = add_debt(&fx, -30.0, 90.0, Some(&shares)).await;
    fx.service.send_split(id).await.unwrap();

    assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0]);
}

#[tokio::test]
async fn test_a_repayment_of_another_amount_is_drifted_and_shows_who_paid() {
    for provider in BOTH {
        let fx = fixture(provider);
        let id = add_split(&fx, "100.00", "-100.00");
        fx.service.send_split(id).await.unwrap();
        let (me, friend) = (&fx.payer_external_id, &fx.member_external_ids[0]);

        let item = check_after(&fx, |expense| {
            expense.cost = "90.00".to_string();
            set_shares(expense, me, "0.00", "90.00");
            set_shares(expense, friend, "90.00", "0.00");
        })
        .await;

        assert_eq!(local_shares(&item), [(friend.as_str(), "100.00", "0.00")]);
        assert_eq!(item.local_total, None);
    }
}

#[tokio::test]
async fn test_a_debt_share_changed_on_the_provider_is_drifted_and_shows_every_share() {
    for provider in BOTH {
        let fx = fixture(provider);
        let shares = [("0.00", "50.00"), ("100.00", "50.00")];
        let id = add_debt(&fx, -50.0, 100.0, Some(&shares)).await;
        fx.service.send_split(id).await.unwrap();
        let (me, friend) = (&fx.payer_external_id, &fx.member_external_ids[0]);

        let item = check_after(&fx, |expense| {
            set_shares(expense, me, "0.00", "60.00");
            set_shares(expense, friend, "100.00", "40.00");
        })
        .await;

        assert_eq!(
            local_shares(&item),
            [
                (friend.as_str(), "100.00", "50.00"),
                (me.as_str(), "0.00", "50.00")
            ]
        );
        assert_eq!(item.local_total.as_deref(), Some("100.00"));
    }
}

#[tokio::test]
async fn test_a_change_of_currency_is_drifted() {
    let fx = fixture(SplitProviderType::Splitwise);
    let id = add_split(&fx, "-100.00", "50.00");
    fx.service.send_split(id).await.unwrap();

    let item = check_after(&fx, |expense| expense.currency_code = "USD".to_string()).await;

    assert_eq!(item.local_currency.as_deref(), Some("EUR"));
    assert_eq!(item.external_currency.as_deref(), Some("USD"));
}

/// Shared equally, both people owe the same whoever paid, so owed shares alone match.
#[tokio::test]
async fn test_a_sync_does_not_link_an_expense_the_other_person_paid() {
    let fx = fixture(SplitProviderType::Splitwise);
    let theirs = add_split(&fx, "-100.00", "50.00");
    fx.service.send_split(theirs).await.unwrap();
    let mut expense = fx.stub.expenses().remove(0);
    // An expense nobody in MOC owns yet, with payer and debtor swapped.
    expense.external_expense_id = "swapped".to_string();
    set_shares(&mut expense, &fx.payer_external_id, "0.00", "50.00");
    set_shares(&mut expense, &fx.member_external_ids[0], "100.00", "50.00");
    fx.stub.seed_expense(expense);

    let ours = add_split(&fx, "-100.00", "50.00");
    let answer = fx.service.send_split(ours).await.unwrap();

    assert_eq!(answer["status"], "created");
    assert_ne!(fx.linked_expense_id(ours).as_deref(), Some("swapped"));
}

#[tokio::test]
async fn test_a_sync_does_not_link_the_same_amount_in_another_currency() {
    let fx = fixture(SplitProviderType::Splitwise);
    let first = add_split(&fx, "-100.00", "50.00");
    fx.service.send_split(first).await.unwrap();
    let mut dollars = fx.stub.expenses().remove(0);
    dollars.external_expense_id = "dollars".to_string();
    dollars.currency_code = "USD".to_string();
    fx.stub.seed_expense(dollars);

    let second = add_split(&fx, "-100.00", "50.00");
    let answer = fx.service.send_split(second).await.unwrap();

    assert_eq!(answer["status"], "created");
    assert_ne!(fx.linked_expense_id(second).as_deref(), Some("dollars"));
    assert_eq!(fx.stub.created()[1].currency_code, "EUR");
}

/// Eight transactions, added out of date order, and their ids as a report should list them:
/// newest first, and by id for the two of the same second.
fn add_out_of_order(fx: &GroupFixture) -> Vec<Uuid> {
    let mut added: Vec<(&str, Uuid)> = ["14", "03", "21", "09", "28", "03", "17", "06"]
        .into_iter()
        .enumerate()
        .map(|(n, day)| {
            // Each has its own amount, or a sync links it to an earlier expense.
            let amount = format!("-{}.00", 100 + 2 * n);
            let date = format!("2026-12-{day}T12:00:00Z");
            let people = &fx.person_ids[..1];
            let id = fx.add_transaction_with_group("Dinner", &amount, &date, None, people);
            (day, id)
        })
        .collect();
    added.sort_by(|a, b| b.cmp(a));
    added.into_iter().map(|(_, id)| id).collect()
}

#[tokio::test]
async fn test_drifted_items_are_listed_newest_first() {
    let fx = fixture(SplitProviderType::Splitwise);
    let expected = add_out_of_order(&fx);
    for id in &expected {
        fx.service.send_split(*id).await.unwrap();
    }
    for mut expense in fx.stub.expenses() {
        fx.stub.take_expense(&expense.external_expense_id);
        expense.currency_code = "USD".to_string();
        fx.stub.seed_expense(expense);
    }

    let report = check(&fx).await;

    let listed: Vec<Uuid> = report.drifted.iter().map(|i| i.transaction_id).collect();
    assert_eq!(listed, expected);
}

#[tokio::test]
async fn test_items_missing_on_the_provider_are_listed_newest_first() {
    let fx = fixture(SplitProviderType::Splitwise);
    let expected = add_out_of_order(&fx);

    let report = check(&fx).await;

    let missing = &report.missing_on_external;
    let listed: Vec<Uuid> = missing.iter().map(|i| i.transaction_id).collect();
    assert_eq!(listed, expected);
}

#[tokio::test]
async fn test_items_missing_locally_are_listed_newest_first() {
    let fx = fixture(SplitProviderType::Splitwise);
    let id = add_split(&fx, "-100.00", "50.00");
    fx.service.send_split(id).await.unwrap();
    let synced = fx.stub.expenses().remove(0);
    for (id, date) in [
        ("b", "2026-12-14T12:00:00Z"),
        ("unreadable", "someday"),
        ("a", "2026-12-14T12:00:00Z"),
        // An hour before the two above, although its text sorts after them.
        ("offset", "2026-12-14T13:00:00+02:00"),
        ("newest", "2026-12-28T12:00:00.000Z"),
        ("oldest", "2026-12-03T12:00:00Z"),
    ] {
        let mut expense = synced.clone();
        expense.external_expense_id = id.to_string();
        expense.date = date.to_string();
        fx.stub.seed_expense(expense);
    }

    let report = check(&fx).await;

    let missing = &report.missing_on_local;
    let listed: Vec<&str> = missing
        .iter()
        .map(|i| i.external_expense_id.as_str())
        .collect();
    assert_eq!(
        listed,
        ["newest", "a", "b", "offset", "oldest", "unreadable"]
    );
}

/// One synced transaction, behind `others` expenses that only the provider has.
async fn synced_behind(provider: SplitProviderType, others: usize) -> GroupFixture {
    let fx = fixture(provider);
    let id = add_split(&fx, "-100.00", "50.00");
    fx.service.send_split(id).await.unwrap();
    let synced = fx.stub.expenses().remove(0);
    fx.stub.take_expense(&synced.external_expense_id);
    for n in 0..others {
        let mut expense = synced.clone();
        expense.external_expense_id = format!("other-{n}");
        fx.stub.seed_expense(expense);
    }
    fx.stub.seed_expense(synced);
    fx
}

/// The offsets a check asks for, leaving out the searches the sync made.
async fn check_offsets(fx: &GroupFixture) -> (DriftReport, Vec<u32>) {
    let before = fx.stub.searched_offsets().len();
    let report = check(fx).await;
    (report, fx.stub.searched_offsets().split_off(before))
}

#[tokio::test]
async fn test_a_check_reads_every_page_of_expenses() {
    for provider in BOTH {
        for (others, offsets) in [
            (199, vec![0]),
            (200, vec![0, 200]),
            (450, vec![0, 200, 400]),
        ] {
            let fx = synced_behind(provider, others).await;

            let (report, asked) = check_offsets(&fx).await;

            // The synced one is last, so it is only found on the last page.
            let expected = [1, 0, 0, others as i64];
            assert_eq!(counts(&report), expected, "{provider} {others}");
            assert_eq!(asked, offsets, "{provider} {others}");
        }
    }
}

#[tokio::test]
async fn test_a_check_ends_when_the_provider_ignores_the_offset() {
    let fx = synced_behind(SplitProviderType::Splitwise, 205).await;
    fx.stub.ignore_offsets();

    let (report, asked) = check_offsets(&fx).await;

    assert_eq!(asked, [0, 200]);
    assert_eq!(report.summary.missing_on_local, 200);
}

/// A Splitwise list, and the offsets it was asked for.
struct SplitwiseList {
    expenses: Vec<Value>,
    asked: Mutex<Vec<usize>>,
}

impl SplitwiseList {
    /// Never more than 100 at a time, whatever the limit says.
    async fn page(
        State(this): State<Arc<Self>>,
        Query(query): Query<HashMap<String, String>>,
    ) -> Json<Value> {
        let offset = query.get("offset").map_or(0, |o| o.parse().unwrap());
        this.asked.lock().unwrap().push(offset);
        let page: Vec<&Value> = this.expenses.iter().skip(offset).take(100).collect();
        Json(json!({ "expenses": page }))
    }
}

/// Splitwise lists deleted expenses too, and may send fewer than it was asked for. Neither
/// is the end of the list.
#[tokio::test]
async fn test_a_check_reads_past_deleted_expenses_and_short_splitwise_pages() {
    let fx = fixture(SplitProviderType::Splitwise);
    let credentials = json!({ "access_token": "fake", "splitwise_user_id": 900001 });
    let encrypted = encryption::encrypt_credentials(&credentials).unwrap();
    diesel::update(split_providers::table.find(fx.provider_id))
        .set(split_providers::credentials.eq(json!({ "encrypted": encrypted })))
        .execute(&mut fx.pool.get().unwrap())
        .unwrap();
    let expense = |id: usize| {
        let deleted_at = (id < 100 || id == 150).then_some(DATE);
        json!({
            "id": id, "description": "Dinner", "cost": "10.0", "currency_code": "EUR",
            "date": DATE, "deleted_at": deleted_at,
            "users": [{
                "user": { "id": 900001, "first_name": "Local" },
                "paid_share": "10.0", "owed_share": "5.0",
            }],
        })
    };
    let list = Arc::new(SplitwiseList {
        expenses: (0..250).map(expense).collect(),
        asked: Mutex::default(),
    });
    let app = Router::new()
        .route("/get_expenses", get(SplitwiseList::page))
        .with_state(list.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let report = check_with(
        &fx,
        vec![Arc::new(SplitwiseProvider::with_base_url(base_url))],
    )
    .await;

    assert_eq!(counts(&report), [0, 0, 0, 149]);
    assert_eq!(*list.asked.lock().unwrap(), [0, 100, 200, 250]);
}

/// A synced transaction shared with one person on Splitwise and one on SplitPro (#340).
struct AcrossProviders {
    fx: GroupFixture,
    service: SplitSyncService,
    splitpro: Arc<StubSplitProvider>,
    transaction: Uuid,
}

impl AcrossProviders {
    async fn synced() -> Self {
        let fx = fixture(SplitProviderType::Splitwise);
        let (service, splitpro, _, nikil) = with_splitpro_nikil(&fx);
        let people = [fx.person_ids[0], nikil];
        let transaction = fx.add_transaction_with_group("Dinner", "-45.00", DATE, None, &people);
        service.send_split(transaction).await.unwrap();
        // The stubs both count from 1, so the two expenses have the same id.
        assert_eq!(
            fx.linked_expense_id(transaction).unwrap(),
            expense_id(&fx.stub)
        );
        assert_eq!(expense_id(&fx.stub), expense_id(&splitpro));
        Self {
            fx,
            service,
            splitpro,
            transaction,
        }
    }

    async fn check(&self) -> DriftReport {
        check_with(&self.fx, vec![self.fx.stub.clone(), self.splitpro.clone()]).await
    }

    async fn push_to(&self, provider_type: SplitProviderType) -> BulkSyncReport {
        let item = SyncItem {
            provider_type: Some(provider_type),
            ..bulk_push(self.transaction)
        };
        execute_bulk_sync(&self.service, &self.fx.pool, self.fx.user_id, vec![item]).await
    }
}

fn expense_id(stub: &StubSplitProvider) -> String {
    stub.expenses().remove(0).external_expense_id
}

/// Change what an expense costs, behind MOC's back.
fn change_cost(stub: &StubSplitProvider) {
    let mut expense = stub.expenses().remove(0);
    stub.take_expense(&expense.external_expense_id);
    expense.cost = "99.00".to_string();
    stub.seed_expense(expense);
}

#[tokio::test]
async fn test_a_transaction_synced_to_two_providers_is_not_drifted() {
    let across = AcrossProviders::synced().await;
    assert_eq!(counts(&across.check().await), [2, 0, 0, 0]);

    across.splitpro.take_expense(&expense_id(&across.splitpro));
    let report = across.check().await;
    assert_eq!(counts(&report), [1, 0, 1, 0]);
    let provider = &report.missing_on_external[0].provider_type;
    assert_eq!(*provider, Some(SplitProviderType::SplitPro));
}

/// The report has an item for each provider, so a push of one leaves the other alone.
#[tokio::test]
async fn test_a_push_of_one_provider_leaves_the_other_expense_alone() {
    let across = AcrossProviders::synced().await;
    change_cost(&across.fx.stub);
    across.splitpro.take_expense(&expense_id(&across.splitpro));
    let report = across.check().await;
    assert_eq!(counts(&report), [0, 1, 1, 0]);
    assert_eq!(
        report.drifted[0].provider_type,
        SplitProviderType::Splitwise
    );

    // It was deleted there, so a new one is for the user to pick.
    let pushed = across.push_to(SplitProviderType::SplitPro).await;
    let reason = pushed.items[0].error.as_deref().unwrap();
    assert_eq!(reason, "Pick what to do with it in Links to review");
    assert_eq!(across.splitpro.created_count(), 1);
    choose_new_entry(across.transaction);
    let pushed = across.push_to(SplitProviderType::SplitPro).await;
    assert_eq!(pushed.summary.succeeded, 1, "{:?}", pushed.items);
    assert_eq!(across.splitpro.created_count(), 2);
    assert!(across.fx.stub.updated_expense_ids().is_empty());
    assert_eq!(counts(&across.check().await), [1, 1, 0, 0]);

    let pushed = across.push_to(SplitProviderType::Splitwise).await;
    assert_eq!(pushed.summary.succeeded, 1, "{:?}", pushed.items);
    assert_eq!(counts(&across.check().await), [2, 0, 0, 0]);
}

#[tokio::test]
async fn test_a_push_to_a_provider_the_transaction_is_not_on_is_refused() {
    let fx = fixture(SplitProviderType::Splitwise);
    let id = add_split(&fx, "-100.00", "50.00");
    let refused = fx
        .service
        .sync_transaction_on(id, SplitProviderType::SplitPro)
        .await;
    assert!(refused.unwrap_err().to_string().contains("on splitpro"));
    assert_eq!(fx.stub.created_count(), 0);
}
