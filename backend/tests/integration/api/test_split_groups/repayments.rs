//! A payment that covers several people, or that is only partly a repayment (#363).
//!
//! Each person is sent as having paid their own split. The cost is the total of the splits
//! on that provider, so money that belongs to nobody there is never part of the expense.

use super::drift::{BOTH, DATE, check, counts, fixture, set_shares};
use super::*;
use master_of_coin_backend::models::split_sync_record::NewSplitSyncRecord;

/// Money that came in, split as given.
pub(super) fn add_repayment(fx: &GroupFixture, amount: &str, splits: &[(Uuid, &str)]) -> Uuid {
    let people: Vec<Uuid> = splits.iter().map(|(person, _)| *person).collect();
    let id = fx.add_transaction_with_group("Payback", amount, DATE, None, &people);
    for (person, share) in splits {
        set_split(fx, id, *person, share);
    }
    id
}

fn set_split(fx: &GroupFixture, transaction_id: Uuid, person: Uuid, share: &str) {
    let split = split_id_for(fx, transaction_id, person);
    diesel::update(transaction_splits::table.find(split))
        .set(transaction_splits::amount.eq(-dec(share)))
        .execute(&mut fx.pool.get().unwrap())
        .unwrap();
}

/// The cost, then `(user, paid, owes)` for everyone on the provider's only expense. Fails
/// when the paid or the owed shares don't add up to the cost.
fn only_expense(stub: &StubSplitProvider) -> (String, Vec<(String, String, String)>) {
    let mut expenses = stub.expenses();
    assert_eq!(expenses.len(), 1, "exactly one expense must exist");
    let expense = expenses.remove(0);
    let paid: BigDecimal = expense.users.iter().map(|u| dec(&u.paid_share)).sum();
    let owed: BigDecimal = expense.users.iter().map(|u| dec(&u.owed_share)).sum();
    assert_eq!([&paid, &owed], [&dec(&expense.cost); 2], "shares add up");
    let mut shares: Vec<_> = expense
        .users
        .into_iter()
        .map(|u| (u.external_user_id, u.paid_share, u.owed_share))
        .collect();
    shares.sort();
    (expense.cost, shares)
}

/// What [`only_expense`] gives when these people paid the user back.
fn paid_back(
    fx: &GroupFixture,
    cost: &str,
    people: &[(&str, &str)],
) -> (String, Vec<(String, String, String)>) {
    let zero = || "0.00".to_string();
    let mut shares: Vec<_> = people
        .iter()
        .map(|(id, paid)| (id.to_string(), paid.to_string(), zero()))
        .collect();
    shares.push((fx.payer_external_id.clone(), zero(), cost.to_string()));
    shares.sort();
    (cost.to_string(), shares)
}

pub(super) fn amount_of(fx: &GroupFixture, transaction_id: Uuid) -> BigDecimal {
    transactions::table
        .find(transaction_id)
        .select(transactions::amount)
        .first(&mut fx.pool.get().unwrap())
        .unwrap()
}

fn split_of(fx: &GroupFixture, transaction_id: Uuid, person: Uuid) -> BigDecimal {
    let splits = stored_splits(&fx.pool, transaction_id);
    splits.into_iter().find(|(p, _)| *p == person).unwrap().1
}

/// Change the only expense on the provider, behind MOC's back.
fn change(fx: &GroupFixture, change: impl FnOnce(&mut ExternalExpenseDetail)) -> String {
    let mut expense = fx.stub.expenses().remove(0);
    let id = expense.external_expense_id.clone();
    fx.stub.take_expense(&id);
    change(&mut expense);
    fx.stub.seed_expense(expense);
    id
}

/// The drift check, a second sync and a pull all find nothing to do.
async fn assert_settled(fx: &GroupFixture, id: Uuid) {
    assert_eq!(counts(&check(fx).await), [1, 0, 0, 0]);
    let again = fx.service.sync_transaction(id).await.unwrap();
    assert_eq!(again["status"], "synced");

    let before = (amount_of(fx, id), stored_splits(&fx.pool, id));
    let expense_id = fx.linked_expense_id(id).unwrap();
    fx.service
        .resolve_mismatch(id, &expense_id, "pull")
        .await
        .unwrap();
    assert_eq!((amount_of(fx, id), stored_splits(&fx.pool, id)), before);
}

#[tokio::test]
async fn test_a_payment_for_two_people_sends_each_their_own_share() {
    let fx = fixture(SplitProviderType::Splitwise);
    let (arya, bran) = (fx.person_ids[0], fx.person_ids[1]);
    let id = add_repayment(&fx, "60.00", &[(arya, "20.00"), (bran, "40.00")]);

    fx.service.sync_transaction(id).await.unwrap();

    let ids = &fx.member_external_ids;
    let expected = paid_back(&fx, "60.00", &[(&ids[0], "20.00"), (&ids[1], "40.00")]);
    assert_eq!(only_expense(&fx.stub), expected);
    assert_settled(&fx, id).await;
}

#[tokio::test]
async fn test_a_part_or_all_of_a_payment_sends_only_the_share() {
    for provider in BOTH {
        for share in ["20.00", "60.00"] {
            let fx = fixture(provider);
            let id = add_repayment(&fx, "60.00", &[(fx.person_ids[0], share)]);

            fx.service.sync_transaction(id).await.unwrap();

            let expected = paid_back(&fx, share, &[(&fx.member_external_ids[0], share)]);
            assert_eq!(only_expense(&fx.stub), expected, "{provider}");
            assert_settled(&fx, id).await;
        }
    }
}

#[tokio::test]
async fn test_each_provider_gets_only_its_own_part_of_a_payment() {
    // With the group mapped on Splitwise too: Nikil's part is not the user's there.
    for grouped in [false, true] {
        let fx = fixture(SplitProviderType::Splitwise);
        let (service, splitpro, _, nikil) = with_splitpro_nikil(&fx);
        let arya = fx.person_ids[0];
        let id = add_repayment(&fx, "60.00", &[(arya, "20.00"), (nikil, "35.00")]);
        if grouped {
            label_with_group(&fx, id);
        }

        service.sync_transaction(id).await.unwrap();

        let expected = paid_back(&fx, "20.00", &[(&fx.member_external_ids[0], "20.00")]);
        assert_eq!(only_expense(&fx.stub), expected, "grouped: {grouped}");
        let expected = paid_back(&fx, "35.00", &[("sp-nikil", "35.00")]);
        assert_eq!(only_expense(&splitpro), expected, "grouped: {grouped}");
        let again = service.sync_transaction(id).await.unwrap();
        assert_eq!(again["status"], "synced", "{again}");
    }
}

fn label_with_group(fx: &GroupFixture, transaction_id: Uuid) {
    diesel::update(transactions::table.find(transaction_id))
        .set(transactions::split_group_id.eq(fx.group_id))
        .execute(&mut fx.pool.get().unwrap())
        .unwrap();
}

/// Of an expense, leaving someone out would hand their share to the user, so that is still
/// refused (#106). A refusal from before this rule is cleared.
#[tokio::test]
async fn test_only_the_linked_persons_part_of_a_payment_is_sent() {
    for grouped in [false, true] {
        let fx = setup_group_fixture(GroupFixtureOptions {
            unmapped_members: vec![1],
            ..Default::default()
        });
        let (arya, bran) = (fx.person_ids[0], fx.person_ids[1]);
        let id = add_repayment(&fx, "60.00", &[(arya, "20.00"), (bran, "40.00")]);
        if grouped {
            label_with_group(&fx, id);
        }
        SplitSyncRecordRepository::create(
            &fx.pool,
            NewSplitSyncRecord {
                transaction_split_id: split_id_for(&fx, id, bran),
                split_provider_id: fx.provider_id,
                external_expense_id: None,
                sync_status: "failed".to_string(),
                last_sync_at: None,
                last_error: Some("Bran has no Splitwise mapping.".to_string()),
                retry_count: 0,
            },
        )
        .unwrap();

        fx.service.sync_transaction(id).await.unwrap();

        let expected = paid_back(&fx, "20.00", &[(&fx.member_external_ids[0], "20.00")]);
        assert_eq!(only_expense(&fx.stub), expected, "grouped: {grouped}");
        let record = record_for(&fx, id, bran, fx.provider_id).unwrap();
        assert_eq!(record.sync_status, "deleted");
        assert_eq!(record.last_error, None);
        assert_settled(&fx, id).await;
    }
}

/// The expense there still holds Bran's part. An edit must not take it out unasked.
#[tokio::test]
async fn test_a_person_unlinked_after_the_sync_is_not_dropped_from_the_expense() {
    let fx = fixture(SplitProviderType::Splitwise);
    let (arya, bran) = (fx.person_ids[0], fx.person_ids[1]);
    let id = add_repayment(&fx, "60.00", &[(arya, "20.00"), (bran, "40.00")]);
    fx.service.sync_transaction(id).await.unwrap();
    let sent = only_expense(&fx.stub);
    diesel::delete(person_split_configs::table.filter(person_split_configs::person_id.eq(bran)))
        .execute(&mut fx.pool.get().unwrap())
        .unwrap();
    set_split(&fx, id, arya, "15.00");

    let error = fx.service.sync_on_update(id).await.unwrap_err();

    assert!(
        error.to_string().contains("no Splitwise mapping"),
        "{error}"
    );
    assert_eq!(only_expense(&fx.stub), sent);
}

#[tokio::test]
async fn test_editing_the_shares_of_a_payment_updates_its_expense() {
    let fx = fixture(SplitProviderType::Splitwise);
    let (arya, bran) = (fx.person_ids[0], fx.person_ids[1]);
    let ids = &fx.member_external_ids;
    let id = add_repayment(&fx, "60.00", &[(arya, "20.00"), (bran, "40.00")]);
    fx.service.sync_transaction(id).await.unwrap();

    let edit = json!([
        { "person_id": arya, "amount": 12.5 },
        { "person_id": bran, "amount": 30 },
    ]);
    put_splits(&fx, id, edit).await.unwrap();
    fx.service.sync_on_update(id).await.unwrap();

    let expected = paid_back(&fx, "42.50", &[(&ids[0], "12.50"), (&ids[1], "30.00")]);
    assert_eq!(only_expense(&fx.stub), expected);
    assert_settled(&fx, id).await;

    put_splits(&fx, id, json!([{ "person_id": bran, "amount": 60 }]))
        .await
        .unwrap();
    fx.service.sync_on_update(id).await.unwrap();

    let expected = paid_back(&fx, "60.00", &[(&ids[1], "60.00")]);
    assert_eq!(only_expense(&fx.stub), expected);
    assert_settled(&fx, id).await;
}

/// An expense a friend added for their part is linked, not added a second time.
#[tokio::test]
async fn test_a_sync_finds_an_expense_by_the_share_not_the_payment() {
    let fx = fixture(SplitProviderType::Splitwise);
    let first = add_repayment(&fx, "20.00", &[(fx.person_ids[0], "20.00")]);
    fx.service.sync_transaction(first).await.unwrap();
    let mut theirs = fx.stub.expenses().remove(0);
    theirs.external_expense_id = "theirs".to_string();
    fx.stub.seed_expense(theirs);

    let id = add_repayment(&fx, "60.00", &[(fx.person_ids[0], "20.00")]);
    let answer = fx.service.sync_transaction(id).await.unwrap();

    assert_eq!(answer["status"], "linked");
    assert_eq!(fx.linked_expense_id(id).as_deref(), Some("theirs"));
}

/// As every part payment was sent before #363: all of it paid by the one person.
#[tokio::test]
async fn test_an_expense_sent_with_the_whole_payment_is_drifted_and_a_push_corrects_it() {
    let fx = fixture(SplitProviderType::Splitwise);
    let (me, friend) = (&fx.payer_external_id, &fx.member_external_ids[0]);
    let id = add_repayment(&fx, "60.00", &[(fx.person_ids[0], "20.00")]);
    fx.service.sync_transaction(id).await.unwrap();
    let expense_id = change(&fx, |expense| {
        expense.cost = "60.00".to_string();
        set_shares(expense, me, "0.00", "60.00");
        set_shares(expense, friend, "60.00", "0.00");
    });

    let report = check(&fx).await;
    assert_eq!(counts(&report), [0, 1, 0, 0]);
    let item = &report.drifted[0];
    assert_eq!(item.local_amount, "60.00");
    assert_eq!(item.local_total.as_deref(), Some("20.00"));
    let answer = fx.service.sync_transaction(id).await.unwrap();
    assert_eq!(answer["status"], "mismatch");
    assert_eq!(answer["local_total"], "20.00");
    assert_eq!(answer["totals_differ"], true);
    assert_eq!(answer["local_splits"][0]["owed_share"], "20.00");

    fx.service
        .resolve_mismatch(id, &expense_id, "push")
        .await
        .unwrap();

    assert_eq!(
        only_expense(&fx.stub),
        paid_back(&fx, "20.00", &[(friend, "20.00")])
    );
    assert_settled(&fx, id).await;
}

/// The expense says what each person paid back, not how much money came in.
#[tokio::test]
async fn test_pulling_a_part_payment_changes_the_share_and_keeps_the_payment() {
    let fx = fixture(SplitProviderType::Splitwise);
    let (me, friend) = (&fx.payer_external_id, &fx.member_external_ids[0]);
    let person = fx.person_ids[0];
    let id = add_repayment(&fx, "60.00", &[(person, "20.00")]);
    fx.service.sync_transaction(id).await.unwrap();
    let set = |cost: &str, mine: (&str, &str), theirs: (&str, &str)| {
        change(&fx, |expense| {
            expense.cost = cost.to_string();
            set_shares(expense, me, mine.0, mine.1);
            set_shares(expense, friend, theirs.0, theirs.1);
        })
    };

    let expense_id = set("25.00", ("0.00", "25.00"), ("25.00", "0.00"));
    let pull = || fx.service.resolve_mismatch(id, &expense_id, "pull");
    pull().await.unwrap();
    assert_eq!(amount_of(&fx, id), dec("60.00"));
    assert_eq!(split_of(&fx, id, person), dec("-25.00"));
    assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0]);

    set("70.00", ("0.00", "70.00"), ("70.00", "0.00"));
    let error = pull().await.unwrap_err().to_string();
    assert!(error.contains("cannot exceed"), "{error}");
    set("25.00", ("25.00", "0.00"), ("0.00", "25.00"));
    let error = pull().await.unwrap_err().to_string();
    assert!(error.contains("only part of this payment"), "{error}");
    assert_eq!(amount_of(&fx, id), dec("60.00"));
    assert_eq!(split_of(&fx, id, person), dec("-25.00"));
}

/// The transaction may also have been edited, so what the lost create sent is looked for.
#[tokio::test]
async fn test_a_part_payment_whose_create_got_no_answer_is_found_again() {
    let fx = fixture(SplitProviderType::Splitwise);
    let id = add_repayment(&fx, "60.00", &[(fx.person_ids[0], "20.00")]);
    fx.stub.lose_create_responses(true);
    fx.service.sync_transaction(id).await.unwrap_err();
    fx.stub.lose_create_responses(false);
    set_split(&fx, id, fx.person_ids[0], "30.00");

    fx.service.sync_on_update(id).await.unwrap();

    let expected = paid_back(&fx, "30.00", &[(&fx.member_external_ids[0], "30.00")]);
    assert_eq!(only_expense(&fx.stub), expected);
    assert_settled(&fx, id).await;
}
