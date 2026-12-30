//! What a sync writes, a drift check calls synced, whoever paid (#327).
//!
//! Each transaction is pushed through the sync service and then checked against the same
//! stub provider, so the two can never disagree about who owes whom.

use super::*;
use master_of_coin_backend::models::drift_detection::{DriftReport, DriftedItem};
use master_of_coin_backend::services::drift_detection_service::detect_drift;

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
        },
    )
    .await
    .unwrap()
    .id
}

pub(super) async fn check(fx: &GroupFixture) -> DriftReport {
    let stub: Arc<dyn SplitProviderImpl> = fx.stub.clone();
    let providers = HashMap::from([(stub.provider_type(), stub)]);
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
            fx.service.sync_transaction(id).await.unwrap();

            let report = check(&fx).await;

            assert_eq!(counts(&report), [1, 0, 0, 0], "{provider} {amount}");
            // The sync's own comparison says the same.
            let again = fx.service.sync_transaction(id).await.unwrap();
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
            fx.service.sync_transaction(id).await.unwrap();

            assert_eq!(
                counts(&check(&fx).await),
                [1, 0, 0, 0],
                "{provider} {amount}"
            );
            let again = fx.service.sync_transaction(id).await.unwrap();
            assert_eq!(again["status"], "synced", "{provider} {amount}");
        }
    }
}

#[tokio::test]
async fn test_two_payers_on_a_synced_debt_transaction_are_not_drift() {
    let fx = fixture(SplitProviderType::Splitwise);
    let shares = [("0.00", "30.00"), ("10.00", "25.00"), ("80.00", "35.00")];
    let id = add_debt(&fx, -30.0, 90.0, Some(&shares)).await;
    fx.service.sync_transaction(id).await.unwrap();

    assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0]);
}

#[tokio::test]
async fn test_a_repayment_of_another_amount_is_drifted_and_shows_who_paid() {
    for provider in BOTH {
        let fx = fixture(provider);
        let id = add_split(&fx, "100.00", "-100.00");
        fx.service.sync_transaction(id).await.unwrap();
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
        fx.service.sync_transaction(id).await.unwrap();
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
    fx.service.sync_transaction(id).await.unwrap();

    let item = check_after(&fx, |expense| expense.currency_code = "USD".to_string()).await;

    assert_eq!(item.local_currency.as_deref(), Some("EUR"));
    assert_eq!(item.external_currency.as_deref(), Some("USD"));
}

/// Shared equally, both people owe the same whoever paid, so owed shares alone match.
#[tokio::test]
async fn test_a_sync_does_not_link_an_expense_the_other_person_paid() {
    let fx = fixture(SplitProviderType::Splitwise);
    let theirs = add_split(&fx, "-100.00", "50.00");
    fx.service.sync_transaction(theirs).await.unwrap();
    let mut expense = fx.stub.expenses().remove(0);
    // An expense nobody in MOC owns yet, with payer and debtor swapped.
    expense.external_expense_id = "swapped".to_string();
    set_shares(&mut expense, &fx.payer_external_id, "0.00", "50.00");
    set_shares(&mut expense, &fx.member_external_ids[0], "100.00", "50.00");
    fx.stub.seed_expense(expense);

    let ours = add_split(&fx, "-100.00", "50.00");
    let answer = fx.service.sync_transaction(ours).await.unwrap();

    assert_eq!(answer["status"], "mismatch");
}

#[tokio::test]
async fn test_a_sync_does_not_link_the_same_amount_in_another_currency() {
    let fx = fixture(SplitProviderType::Splitwise);
    let first = add_split(&fx, "-100.00", "50.00");
    fx.service.sync_transaction(first).await.unwrap();
    let mut dollars = fx.stub.expenses().remove(0);
    dollars.external_expense_id = "dollars".to_string();
    dollars.currency_code = "USD".to_string();
    fx.stub.seed_expense(dollars);

    let second = add_split(&fx, "-100.00", "50.00");
    let answer = fx.service.sync_transaction(second).await.unwrap();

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
        fx.service.sync_transaction(*id).await.unwrap();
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
    fx.service.sync_transaction(id).await.unwrap();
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
