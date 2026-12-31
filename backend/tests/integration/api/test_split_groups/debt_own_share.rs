//! A sync of a "paid by others" expense keeps the user's own share (#342), also when they
//! paid a part of it or are not the first person on it. What they owe the payer is that share
//! less the part they paid (#374).

use super::drift::{BOTH, DATE, check, counts, fixture};
use super::repayments::amount_of;
use super::*;
use master_of_coin_backend::schema::split_sync_records;

/// `(paid, owes)` of the user, Arya (the payer of the transaction) and Bran.
type Shares = [(&'static str, &'static str); 3];

const PART_PAID: Shares = [("10.00", "30.00"), ("83.00", "35.00"), ("0.00", "28.00")];
const PAID_NOTHING: Shares = [("0.00", "30.00"), ("93.00", "35.00"), ("0.00", "28.00")];

fn owed_by_user(shares: &Shares) -> &'static str {
    if *shares == PART_PAID {
        "-20.00"
    } else {
        "-30.00"
    }
}

/// A bill of 93.00 of which the user owes 30.00.
async fn add_bill(fx: &GroupFixture, shares: &Shares, user_last: bool) -> Uuid {
    let mut participants = expense_participants(fx, shares);
    if user_last {
        participants.reverse();
    }
    debt_transaction_service::create_debt_transaction(
        &fx.pool,
        fx.user_id,
        CreateDebtTransactionRequest {
            payer_person_id: fx.person_ids[0],
            currency: Some(CurrencyCode::Eur),
            category_id: None,
            title: "Dinner".to_string(),
            amount: -30.0,
            date: DATE.parse().unwrap(),
            notes: None,
            total_cost: Some(93.0),
            expense_participants: Some(participants),
            parts: None,
            split_links: Vec::new(),
        },
    )
    .await
    .unwrap()
    .id
}

async fn sync(fx: &GroupFixture, id: Uuid, owed: &str, expected_status: &str) {
    let result = fx.service.send_split(id).await.unwrap();
    assert_eq!(result["status"], expected_status, "{result}");
    assert_eq!(amount_of(fx, id), dec("-30.00"), "after {expected_status}");
    let splits = stored_splits(&fx.pool, id);
    assert_eq!(splits, [(fx.person_ids[0], dec(owed))]);
}

/// Every way a sync can end takes the user's share from the expense: created, already in
/// sync, and linked to one that was there.
async fn assert_every_sync_keeps_the_share(fx: &GroupFixture, shares: &Shares, user_last: bool) {
    let owed = owed_by_user(shares);
    let id = add_bill(fx, shares, user_last).await;
    sync(fx, id, owed, "created").await;
    sync(fx, id, owed, "synced").await;

    let split = split_id_for(fx, id, fx.person_ids[0]);
    diesel::delete(
        split_sync_records::table.filter(split_sync_records::transaction_split_id.eq(split)),
    )
    .execute(&mut fx.pool.get().unwrap())
    .unwrap();
    sync(fx, id, owed, "linked").await;

    assert_eq!(fx.stub.expenses().len(), 1);
    assert_eq!(counts(&check(fx).await), [1, 0, 0, 0]);
}

/// SplitPro takes one payer only, so this can't be sent there.
#[tokio::test]
async fn test_a_sync_keeps_the_share_of_a_user_who_paid_a_part() {
    for user_last in [false, true] {
        let fx = fixture(SplitProviderType::Splitwise);
        assert_every_sync_keeps_the_share(&fx, &PART_PAID, user_last).await;
    }
}

#[tokio::test]
async fn test_a_sync_keeps_the_share_of_a_user_listed_last() {
    for provider in BOTH {
        let fx = fixture(provider);
        assert_every_sync_keeps_the_share(&fx, &PAID_NOTHING, true).await;
    }
}

/// The expense of a create that got no answer is found again by the next sync.
#[tokio::test]
async fn test_a_bill_whose_create_got_no_answer_keeps_the_users_share() {
    for (shares, user_last) in [(PART_PAID, false), (PAID_NOTHING, true)] {
        let fx = fixture(SplitProviderType::Splitwise);
        let id = add_bill(&fx, &shares, user_last).await;
        fx.stub.lose_create_responses(true);
        fx.service.send_split(id).await.unwrap_err();
        fx.stub.lose_create_responses(false);

        sync(&fx, id, owed_by_user(&shares), "linked").await;

        assert_eq!(fx.stub.expenses().len(), 1);
    }
}
