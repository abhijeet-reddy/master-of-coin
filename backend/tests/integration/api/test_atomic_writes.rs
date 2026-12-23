//! Multi-write service operations are all-or-nothing (#116).
//!
//! Each test makes one write in the middle of a service operation fail (a trigger
//! scoped to rows the test created, see `common::InjectedWriteFailure`) and asserts
//! that the writes before it were rolled back. Before #116 these functions took a
//! fresh pooled connection per write, so the earlier writes stayed committed.

use super::common::{self, AccountFactory, InjectedWriteFailure, PersonFactory, UserCleanup};
use bigdecimal::BigDecimal;
use chrono::Utc;
use diesel::prelude::*;
use master_of_coin_backend::{
    DbPool,
    models::{CreateDebtTransactionRequest, NewTransactionSplit},
    repositories,
    schema::{debt_transaction_metadata, transaction_splits, transactions},
    services::{debt_transaction_service, transaction_service},
};
use std::str::FromStr;
use uuid::Uuid;

struct Fixture {
    pool: DbPool,
    user_id: Uuid,
    account_id: Uuid,
    person_id: Uuid,
    _cleanup: UserCleanup,
}

fn fixture() -> Fixture {
    let pool = common::get_test_db_pool();
    let mut conn = pool.get().expect("Failed to get DB connection");
    let user = common::UserFactory::new().build(&mut conn);
    let account = AccountFactory::new(user.id)
        .name("Atomic Account")
        .build(&mut conn);
    let person = PersonFactory::new(user.id)
        .name("Atomic Friend")
        .build(&mut conn);
    Fixture {
        user_id: user.id,
        account_id: account.id,
        person_id: person.id,
        _cleanup: UserCleanup {
            pool: pool.clone(),
            user_id: user.id,
        },
        pool,
    }
}

fn count_splits(pool: &DbPool, transaction_id: Uuid) -> i64 {
    let mut conn = pool.get().unwrap();
    transaction_splits::table
        .filter(transaction_splits::transaction_id.eq(transaction_id))
        .count()
        .get_result(&mut conn)
        .unwrap()
}

fn count_metadata(pool: &DbPool, transaction_id: Uuid) -> i64 {
    let mut conn = pool.get().unwrap();
    debt_transaction_metadata::table
        .filter(debt_transaction_metadata::transaction_id.eq(transaction_id))
        .count()
        .get_result(&mut conn)
        .unwrap()
}

fn transaction_exists(pool: &DbPool, transaction_id: Uuid) -> bool {
    let mut conn = pool.get().unwrap();
    transactions::table
        .find(transaction_id)
        .count()
        .get_result::<i64>(&mut conn)
        .unwrap()
        == 1
}

fn count_user_transactions(pool: &DbPool, user_id: Uuid) -> i64 {
    let mut conn = pool.get().unwrap();
    transactions::table
        .filter(transactions::user_id.eq(user_id))
        .count()
        .get_result(&mut conn)
        .unwrap()
}

fn debt_request(f: &Fixture, amount: f64) -> CreateDebtTransactionRequest {
    serde_json::from_value(serde_json::json!({
        "payer_person_id": f.person_id,
        "title": "Dinner paid by a friend",
        "amount": amount,
        "date": Utc::now().to_rfc3339(),
    }))
    .unwrap()
}

// ============================================================================
// transaction_service: delete_transaction / permanent_delete_transaction
// ============================================================================

/// A debt transaction (transaction + metadata + split), in the trash.
async fn trashed_debt_transaction(f: &Fixture) -> Uuid {
    let created = debt_transaction_service::create_debt_transaction(
        &f.pool,
        f.user_id,
        debt_request(f, -30.0),
    )
    .await
    .expect("create the debt transaction");
    transaction_service::delete_transaction(&f.pool, created.id, f.user_id)
        .await
        .expect("soft delete");
    created.id
}

#[tokio::test]
async fn permanent_delete_rolls_back_when_the_last_write_fails() {
    let f = fixture();
    let id = trashed_debt_transaction(&f).await;
    assert_eq!(count_splits(&f.pool, id), 1);
    assert_eq!(count_metadata(&f.pool, id), 1);

    let result = {
        let _fail = InjectedWriteFailure::new(
            &f.pool,
            "DELETE",
            "transactions",
            &format!("OLD.id = '{id}'"),
        );
        transaction_service::permanent_delete_transaction(&f.pool, id, f.user_id).await
    };

    assert!(result.is_err(), "the injected failure must surface");
    assert!(transaction_exists(&f.pool, id));
    assert_eq!(
        count_splits(&f.pool, id),
        1,
        "the split (and its sync records) must survive a permanent delete that failed"
    );
    assert_eq!(
        count_metadata(&f.pool, id),
        1,
        "the debt metadata must survive a permanent delete that failed"
    );

    // Nothing is left half-done: once the failure is gone the delete goes through.
    transaction_service::permanent_delete_transaction(&f.pool, id, f.user_id)
        .await
        .expect("permanent delete");
    assert!(!transaction_exists(&f.pool, id));
    assert_eq!(count_splits(&f.pool, id), 0);
    assert_eq!(count_metadata(&f.pool, id), 0);
}

#[tokio::test]
async fn soft_delete_writes_nothing_when_it_fails() {
    let f = fixture();
    let mut conn = f.pool.get().unwrap();
    let txn = common::TransactionFactory::new(f.user_id, f.account_id)
        .amount("-12.34")
        .build(&mut conn);
    repositories::transaction::create_split(
        &f.pool,
        txn.id,
        NewTransactionSplit {
            transaction_id: txn.id,
            person_id: f.person_id,
            amount: BigDecimal::from_str("-6.17").unwrap(),
            sync_skipped: false,
        },
    )
    .await
    .unwrap();

    let result = {
        let _fail = InjectedWriteFailure::new(
            &f.pool,
            "UPDATE",
            "transactions",
            &format!("OLD.id = '{}' AND NEW.is_deleted", txn.id),
        );
        transaction_service::delete_transaction(&f.pool, txn.id, f.user_id).await
    };

    assert!(result.is_err());
    let still_live: bool = transactions::table
        .find(txn.id)
        .select(transactions::is_deleted)
        .first::<bool>(&mut conn)
        .map(|deleted| !deleted)
        .unwrap();
    assert!(still_live, "a failed soft delete leaves the row live");
    assert_eq!(count_splits(&f.pool, txn.id), 1);
}
