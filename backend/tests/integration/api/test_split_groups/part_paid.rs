//! The part of a bill the user already paid is taken off what they owe the payer (#374).
//!
//! The transaction keeps the user's whole share, the split holds what is left of it, and both
//! say the same as the provider's expense.

use super::drift::{BOTH, DATE, add_debt, check, counts, fixture, set_shares};
use super::*;
use master_of_coin_backend::repositories;
use master_of_coin_backend::repositories::budget::calculate_spending_by_currency;
use master_of_coin_backend::services::debt_service;

/// `(paid, owes)` of the user, Arya (the payer of the transaction) and Bran.
const PART_PAID: [(&str, &str); 3] = [("10.00", "30.00"), ("83.00", "35.00"), ("0.00", "28.00")];

/// The amount, the split and what the payer owes the user.
async fn figures(fx: &GroupFixture, id: Uuid) -> [String; 3] {
    let transaction = transaction_service::get_transaction(&fx.pool, id, fx.user_id)
        .await
        .unwrap();
    let splits = transaction.splits.unwrap();
    assert_eq!(splits.len(), 1);
    let balance = debt_service::balance_with(&fx.pool, fx.person_ids[0])
        .await
        .unwrap();
    assert_eq!(balance.debts.len(), 1);
    [
        transaction.amount,
        splits[0].amount.clone(),
        balance.debts[0].net.clone(),
    ]
}

async fn spending(fx: &GroupFixture) -> BigDecimal {
    let (from, to) = ("2026-11-01T00:00:00Z", "2026-12-31T00:00:00Z");
    calculate_spending_by_currency(
        &fx.pool,
        fx.user_id,
        vec![],
        vec![],
        Some(from.parse().unwrap()),
        Some(to.parse().unwrap()),
        vec![],
    )
    .await
    .unwrap()
    .into_iter()
    .map(|row| row.total_user_spending)
    .sum()
}

async fn update(fx: &GroupFixture, id: Uuid, request: serde_json::Value) {
    let request = serde_json::from_value(request).unwrap();
    transaction_service::update_transaction(&fx.pool, id, fx.user_id, request)
        .await
        .unwrap();
}

/// Import an expense that isn't here yet, as "Missing locally" in the drift report does.
async fn import(fx: &GroupFixture, cost: &str, shares: &[(&str, &str)]) -> Uuid {
    let expense_id = format!("imp374{}", &Uuid::new_v4().simple().to_string()[..10]);
    let users: Vec<_> = expense_participants(fx, shares)
        .into_iter()
        .map(|p| {
            json!({"external_user_id": p.external_user_id, "first_name": "Some",
                   "last_name": "One", "paid_share": p.paid_share, "owed_share": p.owed_share})
        })
        .collect();
    let mut expense = external_expense(&expense_id, json!(users));
    expense.cost = cost.to_string();
    expense.provider_type = fx.stub.provider_type();
    expense.date = DATE.to_string();
    fx.stub.seed_expense(expense);
    let item = bulk_pull(&expense_id);
    let mut report = execute_bulk_sync(&fx.service, &fx.pool, fx.user_id, vec![item]).await;
    let item = report.items.remove(0);
    assert_eq!(item.error, None);
    item.transaction_id.unwrap()
}

#[tokio::test]
async fn test_the_paid_part_is_taken_off_the_balance_and_not_off_the_spending() {
    let fx = fixture(SplitProviderType::Splitwise);

    let id = add_debt(&fx, -30.0, 93.0, Some(&PART_PAID)).await;

    assert_eq!(figures(&fx, id).await, ["-30.00", "-20.00", "-20.00"]);
    assert_eq!(spending(&fx).await, dec("30.00"));
}

#[tokio::test]
async fn test_a_share_paid_in_full_leaves_nothing_owed() {
    let fx = fixture(SplitProviderType::Splitwise);
    let shares = [("30.00", "30.00"), ("63.00", "35.00"), ("0.00", "28.00")];

    let id = add_debt(&fx, -30.0, 93.0, Some(&shares)).await;
    fx.service.send_split(id).await.unwrap();

    assert_eq!(figures(&fx, id).await, ["-30.00", "0.00", "0.00"]);
    assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0]);
}

/// Paid more than the own share: the payer owes the user what the payer is short, the others
/// on the bill the rest. None of it lowers what the user spent.
#[tokio::test]
async fn test_a_user_who_paid_too_much_is_owed_what_the_payer_is_short() {
    let cases: [(&[(&str, &str)], &str); 3] = [
        (&[("50.00", "30.00"), ("40.00", "60.00")], "20.00"),
        (
            &[("50.00", "30.00"), ("40.00", "45.00"), ("0.00", "15.00")],
            "5.00",
        ),
        (
            &[("50.00", "30.00"), ("40.00", "20.00"), ("0.00", "40.00")],
            "0.00",
        ),
    ];
    for (shares, owed) in cases {
        let fx = fixture(SplitProviderType::Splitwise);
        let id = add_debt(&fx, -30.0, 90.0, Some(shares)).await;
        assert_eq!(figures(&fx, id).await, ["-30.00", owed, owed]);
        assert_eq!(spending(&fx).await, dec("30.00"), "{owed}");

        update(
            &fx,
            id,
            json!({"parts": [{"amount": "-20.00"}, {"amount": "-10.00"}]}),
        )
        .await;
        assert_eq!(spending(&fx).await, dec("30.00"), "divided, {owed}");

        fx.service.send_split(id).await.unwrap();
        assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0], "{owed}");
    }
}

/// More can be owed back than the whole share: neither an edit nor a pull may refuse that.
#[tokio::test]
async fn test_the_payer_can_owe_more_than_the_users_share() {
    let fx = fixture(SplitProviderType::Splitwise);
    let shares = [("80.00", "10.00"), ("20.00", "90.00")];
    let id = add_debt(&fx, -10.0, 100.0, Some(&shares)).await;
    assert_eq!(figures(&fx, id).await, ["-10.00", "70.00", "70.00"]);
    fx.service.send_split(id).await.unwrap();

    update(&fx, id, json!({"title": "Dinner for two"})).await;
    let item = bulk_pull(&fx.linked_expense_id(id).unwrap());
    let report = execute_bulk_sync(&fx.service, &fx.pool, fx.user_id, vec![item]).await;

    assert_eq!(report.items[0].error, None);
    assert_eq!(figures(&fx, id).await, ["-10.00", "70.00", "70.00"]);
}

#[tokio::test]
async fn test_importing_a_part_paid_expense_matches_the_provider() {
    let fx = fixture(SplitProviderType::Splitwise);

    let id = import(&fx, "93.00", &PART_PAID).await;

    assert_eq!(figures(&fx, id).await, ["-30.00", "-20.00", "-20.00"]);
    assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0]);
}

/// A part paid afterwards on the provider is a difference, and a pull takes it over.
#[tokio::test]
async fn test_a_part_paid_on_the_provider_drifts_and_is_pulled() {
    for provider in BOTH {
        let fx = fixture(provider);
        let paid_nothing = [("0.00", "30.00"), ("93.00", "35.00"), ("0.00", "28.00")];
        let id = add_debt(&fx, -30.0, 93.0, Some(&paid_nothing)).await;
        fx.service.send_split(id).await.unwrap();
        assert_eq!(figures(&fx, id).await, ["-30.00", "-30.00", "-30.00"]);

        let mut expense = fx.stub.expenses().remove(0);
        fx.stub.take_expense(&expense.external_expense_id);
        set_shares(&mut expense, &fx.payer_external_id, "10.00", "30.00");
        set_shares(&mut expense, &fx.member_external_ids[0], "83.00", "35.00");
        // The provider can list the third person before the user.
        expense.users.reverse();
        fx.stub.seed_expense(expense);
        assert_eq!(counts(&check(&fx).await), [0, 1, 0, 0], "{provider}");

        let item = bulk_pull(&fx.linked_expense_id(id).unwrap());
        let report = execute_bulk_sync(&fx.service, &fx.pool, fx.user_id, vec![item]).await;

        assert_eq!(report.items[0].error, None, "{provider}");
        assert_eq!(figures(&fx, id).await, ["-30.00", "-20.00", "-20.00"]);
        assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0], "{provider}");
    }
}

/// Rows stored before this rule hold the whole share. They show up as a difference instead of
/// passing for synced, and any edit puts them right.
#[tokio::test]
async fn test_a_split_with_the_whole_share_is_a_difference() {
    let fx = fixture(SplitProviderType::Splitwise);
    let id = add_debt(&fx, -30.0, 93.0, Some(&PART_PAID)).await;
    fx.service.send_split(id).await.unwrap();
    let split = split_id_for(&fx, id, fx.person_ids[0]);
    diesel::update(transaction_splits::table.find(split))
        .set(transaction_splits::amount.eq(dec("-30.00")))
        .execute(&mut fx.pool.get().unwrap())
        .unwrap();
    assert_eq!(counts(&check(&fx).await), [0, 1, 0, 0]);

    update(&fx, id, json!({"title": "Dinner in town"})).await;

    assert_eq!(figures(&fx, id).await, ["-30.00", "-20.00", "-20.00"]);
    assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0]);
}

/// The user is found by their own id, wherever they are listed.
#[tokio::test]
async fn test_editing_the_details_takes_the_users_own_shares() {
    for user_last in [false, true] {
        let fx = fixture(SplitProviderType::Splitwise);
        let id = add_debt(&fx, -30.0, 93.0, Some(&PART_PAID)).await;
        let shares = [("15.00", "40.00"), ("85.00", "35.00"), ("0.00", "25.00")];
        let mut participants = expense_participants(&fx, &shares);
        if user_last {
            participants.reverse();
        }

        let details = json!({"total_cost": 100.0, "expense_participants": participants});
        let updated = debt_transaction_service::update_expense_details(
            &fx.pool,
            fx.user_id,
            id,
            serde_json::from_value(details).unwrap(),
        )
        .await
        .unwrap();

        assert_eq!(updated.splits.unwrap()[0].amount, "-25.00");
        assert_eq!(
            figures(&fx, id).await,
            ["-40.00", "-25.00", "-25.00"],
            "user last: {user_last}"
        );
    }
}

/// `PUT /transactions/:id` can change the amount alone. The split follows it.
#[tokio::test]
async fn test_a_new_amount_moves_the_split_with_it() {
    let fx = fixture(SplitProviderType::Splitwise);
    let id = add_debt(&fx, -30.0, 93.0, Some(&PART_PAID)).await;
    for (amount, owed) in [("-45.00", "-35.00"), ("-12.50", "-2.50")] {
        update(&fx, id, json!({"amount": amount})).await;
        assert_eq!(figures(&fx, id).await, [amount, owed, owed]);
    }

    let fx = fixture(SplitProviderType::Splitwise);
    let id = add_debt(&fx, -30.0, 30.0, None).await;
    for amount in ["-45.00", "-12.50"] {
        update(&fx, id, json!({"amount": amount})).await;
        assert_eq!(figures(&fx, id).await, [amount; 3], "without participants");
    }
}

/// Without a link to a provider the user is the one without an id.
#[tokio::test]
async fn test_a_payer_who_is_not_linked_is_told_apart_by_name() {
    let fx = fixture(SplitProviderType::Splitwise);
    repositories::person_split_config::delete_config(&fx.pool, fx.person_ids[0])
        .await
        .unwrap();
    let person = repositories::person::find_by_id(&fx.pool, fx.person_ids[0])
        .await
        .unwrap();
    let request = json!({
        "payer_person_id": person.id, "currency": "EUR", "title": "Dinner",
        "amount": -30.0, "date": DATE, "total_cost": 93.0,
        "expense_participants": [
            {"name": person.name, "paid_share": "83.00", "owed_share": "63.00"},
            {"name": "Me", "paid_share": "10.00", "owed_share": "30.00"},
        ],
    });
    let created = debt_transaction_service::create_debt_transaction(
        &fx.pool,
        fx.user_id,
        serde_json::from_value(request).unwrap(),
    )
    .await
    .unwrap();

    assert_eq!(
        figures(&fx, created.id).await,
        ["-30.00", "-20.00", "-20.00"]
    );
}
