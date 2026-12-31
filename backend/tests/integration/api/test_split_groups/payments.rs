//! Payments the user made, as each provider holds them (#364).
//!
//! Like money that comes in (#363), only the parts of people on the provider are sent. They
//! are what an expense with the same splits would refuse to leave out (#106).

use super::drift::{BOTH, check, counts, fixture, set_shares};
use super::external_writes::{Api, DATE, NEW_ENTRY, call, splits};
use super::repayments::{add_repayment, amount_of};
use super::*;
use http::Method;
use master_of_coin_backend::models::UpdateTransactionRequest;
use master_of_coin_backend::models::payment::Payment;
use master_of_coin_backend::repositories;
use serde_json::Value;

/// A payment with these splits; `amount` is negative when the user sent it.
fn add_payment(fx: &GroupFixture, amount: &str, splits: &[(Uuid, &str)]) -> Uuid {
    let id = add_repayment(fx, amount, splits);
    let mut conn = fx.pool.get().unwrap();
    if amount.starts_with('-') {
        for (person, share) in splits {
            diesel::update(transaction_splits::table.find(split_id_for(fx, id, *person)))
                .set(transaction_splits::amount.eq(dec(share)))
                .execute(&mut conn)
                .unwrap();
        }
    }
    let payment = Payment {
        transaction_id: id,
        person_id: Some(splits[0].0),
    };
    repositories::payment::store_conn(&mut conn, &payment).unwrap();
    id
}

async fn edit(fx: &GroupFixture, id: Uuid, body: Value) -> Result<(), String> {
    let request: UpdateTransactionRequest = serde_json::from_value(body).unwrap();
    transaction_service::update_transaction(&fx.pool, id, fx.user_id, request)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The cost of the provider's only expense, then `(user, paid, owes)`.
fn only_expense(stub: &StubSplitProvider) -> (String, Vec<(String, String, String)>) {
    let mut expenses = stub.expenses();
    assert_eq!(expenses.len(), 1, "exactly one expense must exist");
    let expense = expenses.remove(0);
    let mut shares: Vec<_> = expense
        .users
        .into_iter()
        .map(|u| (u.external_user_id, u.paid_share, u.owed_share))
        .collect();
    shares.sort();
    (expense.cost, shares)
}

/// The user paid `cost`, and these people owe it.
fn paid_to(
    me: &str,
    cost: &str,
    people: &[(&str, &str)],
) -> (String, Vec<(String, String, String)>) {
    let zero = || "0.00".to_string();
    let mut shares: Vec<_> = people
        .iter()
        .map(|(id, owed)| (id.to_string(), zero(), owed.to_string()))
        .collect();
    shares.push((me.to_string(), cost.to_string(), zero()));
    shares.sort();
    (cost.to_string(), shares)
}

fn one_unlinked() -> GroupFixture {
    setup_group_fixture(GroupFixtureOptions {
        unmapped_members: vec![1],
        ..Default::default()
    })
}

async fn assert_settled(fx: &GroupFixture, id: Uuid) {
    assert_eq!(counts(&check(fx).await), [1, 0, 0, 0]);
    let again = fx.service.send_split(id).await.unwrap();
    assert_eq!(again["status"], "synced", "{again}");
    let before = (amount_of(fx, id), stored_splits(&fx.pool, id));
    let expense_id = fx.linked_expense_id(id).unwrap();
    fx.service
        .resolve_mismatch(id, &expense_id, "pull")
        .await
        .unwrap();
    assert_eq!((amount_of(fx, id), stored_splits(&fx.pool, id)), before);
}

#[tokio::test]
async fn test_a_payment_sent_to_two_people_is_one_expense_with_their_shares() {
    for provider in BOTH {
        let fx = fixture(provider);
        let (arya, bran) = (fx.person_ids[0], fx.person_ids[1]);
        let ids = &fx.member_external_ids;
        let id = add_payment(&fx, "-60.00", &[(arya, "20.00"), (bran, "40.00")]);

        fx.service.send_split(id).await.unwrap();

        let people = [(ids[0].as_str(), "20.00"), (ids[1].as_str(), "40.00")];
        let expected = paid_to(&fx.payer_external_id, "60.00", &people);
        assert_eq!(only_expense(&fx.stub), expected, "{provider}");
        assert_settled(&fx, id).await;
    }
}

#[tokio::test]
async fn test_only_the_linked_persons_part_of_a_payment_to_them_is_sent() {
    let fx = one_unlinked();
    let (arya, bran) = (fx.person_ids[0], fx.person_ids[1]);
    let friend = fx.member_external_ids[0].as_str();
    let me = fx.payer_external_id.as_str();
    let id = add_payment(&fx, "-60.00", &[(arya, "20.00"), (bran, "40.00")]);

    fx.service.send_split(id).await.unwrap();

    assert_eq!(
        only_expense(&fx.stub),
        paid_to(me, "20.00", &[(friend, "20.00")])
    );
    assert_settled(&fx, id).await;

    // An edit moves the share there, and the trash and back removes and returns it.
    let splits = json!([
        { "person_id": arya, "amount": "35" }, { "person_id": bran, "amount": "25" },
    ]);
    edit(&fx, id, json!({ "splits": splits })).await.unwrap();
    fx.service.sync_on_update(id).await.unwrap();
    let sent = paid_to(me, "35.00", &[(friend, "35.00")]);
    assert_eq!(only_expense(&fx.stub), sent);
    assert_settled(&fx, id).await;
    transaction_service::delete_transaction(&fx.pool, id, fx.user_id)
        .await
        .unwrap();
    fx.service.on_transaction_soft_deleted(id).await.unwrap();
    assert!(fx.stub.expenses().is_empty());
    transaction_service::restore_transaction(&fx.pool, id, fx.user_id)
        .await
        .unwrap();
    fx.service.on_transaction_restored(id).await.unwrap();
    assert_eq!(only_expense(&fx.stub), sent);

    // As an expense, Bran's 25.00 would become the user's own share there.
    edit(&fx, id, json!({ "payment": null })).await.unwrap();
    let error = fx.service.sync_on_update(id).await.unwrap_err().to_string();
    assert!(error.contains("no Splitwise mapping"), "{error}");
    assert_eq!(only_expense(&fx.stub), sent);
}

#[tokio::test]
async fn test_each_provider_gets_its_own_part_of_a_payment_to_people() {
    let fx = fixture(SplitProviderType::Splitwise);
    let (service, splitpro, _, nikil) = with_splitpro_nikil(&fx);
    let id = add_payment(
        &fx,
        "-60.00",
        &[(fx.person_ids[0], "20.00"), (nikil, "40.00")],
    );

    service.send_split(id).await.unwrap();

    let friend = fx.member_external_ids[0].as_str();
    let expected = paid_to(&fx.payer_external_id, "20.00", &[(friend, "20.00")]);
    assert_eq!(only_expense(&fx.stub), expected);
    let (cost, shares) = only_expense(&splitpro);
    assert_eq!(cost, "40.00");
    let nikil = ("sp-nikil", "0.00", "40.00");
    assert!(
        shares
            .iter()
            .any(|(id, paid, owed)| (id.as_str(), paid.as_str(), owed.as_str()) == nikil),
        "{shares:?}"
    );
}

/// A pull never leaves a payment whose parts don't add up to it.
#[tokio::test]
async fn test_a_pull_that_breaks_the_total_of_a_payment_is_refused() {
    // More than the payment leaves room for, or less than it needs.
    for (sign, part, reason) in [
        ("-", "25.00", "cannot exceed"),
        ("", "25.00", "cannot exceed"),
        ("-", "15.00", "no longer add up"),
        ("", "15.00", "no longer add up"),
    ] {
        let fx = one_unlinked();
        let splits = [(fx.person_ids[0], "20.00"), (fx.person_ids[1], "40.00")];
        let id = add_payment(&fx, &format!("{sign}60.00"), &splits);
        fx.service.send_split(id).await.unwrap();
        let before = (amount_of(&fx, id), stored_splits(&fx.pool, id));
        let mut expense = fx.stub.expenses().remove(0);
        let expense_id = expense.external_expense_id.clone();
        fx.stub.take_expense(&expense_id);
        expense.cost = part.to_string();
        let (me, friend) = (&fx.payer_external_id, &fx.member_external_ids[0]);
        let (payer, other) = if sign == "-" {
            (me, friend)
        } else {
            (friend, me)
        };
        set_shares(&mut expense, payer, part, "0.00");
        set_shares(&mut expense, other, "0.00", part);
        fx.stub.seed_expense(expense);

        let pull = fx.service.resolve_mismatch(id, &expense_id, "pull").await;

        let error = pull.unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
        assert_eq!((amount_of(&fx, id), stored_splits(&fx.pool, id)), before);
    }
}

/// With everybody on the provider the expense says all of it, so a pull can change it.
#[tokio::test]
async fn test_a_pull_changes_a_whole_payment_but_never_gives_the_user_a_share() {
    let fx = fixture(SplitProviderType::Splitwise);
    let (me, friend) = (&fx.payer_external_id, &fx.member_external_ids[0]);
    let id = add_payment(&fx, "-60.00", &[(fx.person_ids[0], "60.00")]);
    fx.service.send_split(id).await.unwrap();
    let expense_id = fx.linked_expense_id(id).unwrap();
    let set = |cost: &str, mine: &str, theirs: &str| {
        let mut expense = fx.stub.expenses().remove(0);
        fx.stub.take_expense(&expense_id);
        expense.cost = cost.to_string();
        set_shares(&mut expense, me, cost, mine);
        set_shares(&mut expense, friend, "0.00", theirs);
        fx.stub.seed_expense(expense);
    };

    set("45.00", "0.00", "45.00");
    let pull = || fx.service.resolve_mismatch(id, &expense_id, "pull");
    pull().await.unwrap();
    assert_eq!(amount_of(&fx, id), dec("-45.00"));
    assert_eq!(stored_splits(&fx.pool, id)[0].1, dec("45.00"));

    set("45.00", "15.00", "30.00");
    let error = pull().await.unwrap_err().to_string();
    assert!(error.contains("a payment has none"), "{error}");
    assert_eq!(amount_of(&fx, id), dec("-45.00"));
}

/// What the user confirms names only the person who is on the provider.
#[tokio::test]
async fn test_a_payment_is_listed_before_it_is_sent() {
    for sign in ["-", ""] {
        let fx = one_unlinked();
        let api = Api::new(&fx).await;
        let request = call(
            Method::POST,
            "/transactions",
            json!({
                "account_id": fx.account_id,
                "title": "Payment",
                "amount": format!("{sign}60.00"),
                "date": DATE,
                "splits": splits(&fx, &["20.00", "40.00"]),
                "payment": { "person_id": fx.person_ids[1] },
                "split_links": NEW_ENTRY.clone(),
            }),
        );

        let (writes, confirm) = api.ask(&request).await;
        assert_eq!(writes.len(), 1, "{writes:?}");
        assert_eq!(writes[0]["action"], "create", "{writes:?}");
        assert_eq!(
            writes[0]["people"].as_array().unwrap().len(),
            1,
            "{writes:?}"
        );
        assert_eq!(fx.stub.created_count(), 0);

        assert_success(&api.send(&request, Some(&confirm)).await);
        assert_eq!(fx.stub.created_count(), 1);
        assert_eq!(fx.stub.expenses()[0].cost, "20.00");
    }
}

/// The question before the save follows the same rule as the sync after it.
#[tokio::test]
async fn test_a_payment_is_matched_by_the_linked_part_before_it_is_saved() {
    let fx = one_unlinked();
    let (arya, bran) = (fx.person_ids[0], fx.person_ids[1]);
    let token = fixture_token(&fx);
    let server = create_test_server_with_split_sync(fx.service.clone()).await;
    let row = |is_payment: bool| {
        json!({
            "key": "a", "title": "Payment", "amount": "-60.00", "date": "2026-12-24T18:30:00Z",
            "account_id": fx.account_id, "is_payment": is_payment,
            "splits": [{ "person_id": arya, "amount": "20" }, { "person_id": bran, "amount": "40" }],
        })
    };
    for (is_payment, status) in [(true, "checked"), (false, "blocked")] {
        let body = json!({ "rows": [row(is_payment)] });
        let response = post_authenticated(&server, "/api/v1/split-matches", &token, &body).await;
        assert_status(&response, 200);
        let answer: Value = response.json();
        let row = &answer["rows"][0];
        assert_eq!(row["providers"][0]["status"], status, "{row}");
        assert_eq!(row["not_connected"], json!([bran]));
    }

    // Saved without a choice, it waits in Links to review.
    let body = json!({
        "account_id": fx.account_id, "title": "Payment", "amount": "-60.00",
        "date": "2026-12-24T18:30:00Z", "splits": row(true)["splits"],
        "payment": { "person_id": bran },
        "split_links": [{ "provider_type": "splitwise", "action": "create" }],
    });
    let response = post_authenticated(&server, "/api/v1/transactions", &token, &body).await;
    assert_status(&response, 201);
    let friend = fx.member_external_ids[0].as_str();
    let expected = paid_to(&fx.payer_external_id, "20.00", &[(friend, "20.00")]);
    assert_eq!(only_expense(&fx.stub), expected);
}
