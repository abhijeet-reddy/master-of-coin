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
    models::{
        CreateAccountRequest, CreateDebtTransactionRequest, NewTransactionSplit,
        UpdateAccountRequest, debt_transaction_metadata::UpdateExpenseDetailsRequest,
    },
    repositories,
    schema::{accounts, debt_transaction_metadata, transaction_splits, transactions},
    services::{account_service, debt_service, debt_transaction_service, transaction_service},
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

// ============================================================================
// account_service: create_account / update_account
// ============================================================================

fn count_user_accounts(pool: &DbPool, user_id: Uuid) -> i64 {
    let mut conn = pool.get().unwrap();
    accounts::table
        .filter(accounts::user_id.eq(user_id))
        .count()
        .get_result(&mut conn)
        .unwrap()
}

#[tokio::test]
async fn create_account_leaves_no_account_when_the_opening_balance_fails() {
    let f = fixture();
    let accounts_before = count_user_accounts(&f.pool, f.user_id);
    let request: CreateAccountRequest = serde_json::from_value(serde_json::json!({
        "name": "Savings with an opening balance",
        "account_type": "SAVINGS",
        "initial_balance": 250.0,
    }))
    .unwrap();

    let result = {
        let _fail = InjectedWriteFailure::new(
            &f.pool,
            "INSERT",
            "transactions",
            &format!("NEW.user_id = '{}'", f.user_id),
        );
        account_service::create_account(&f.pool, f.user_id, request).await
    };

    assert!(result.is_err(), "the injected failure must surface");
    assert_eq!(
        count_user_accounts(&f.pool, f.user_id),
        accounts_before,
        "no account may be left behind without its opening balance"
    );
    assert_eq!(count_user_transactions(&f.pool, f.user_id), 0);
}

#[tokio::test]
async fn update_account_keeps_the_old_name_when_archiving_fails() {
    let f = fixture();
    let request: UpdateAccountRequest = serde_json::from_value(serde_json::json!({
        "name": "Renamed and archived",
        "is_active": false,
    }))
    .unwrap();

    let result = {
        let _fail = InjectedWriteFailure::new(
            &f.pool,
            "UPDATE",
            "accounts",
            &format!(
                "OLD.id = '{}' AND NEW.archived_at IS DISTINCT FROM OLD.archived_at",
                f.account_id
            ),
        );
        account_service::update_account(&f.pool, f.account_id, f.user_id, request).await
    };

    assert!(result.is_err(), "the injected failure must surface");
    let mut conn = f.pool.get().unwrap();
    let (name, archived_at): (String, Option<chrono::DateTime<Utc>>) = accounts::table
        .find(f.account_id)
        .select((accounts::name, accounts::archived_at))
        .first(&mut conn)
        .unwrap();
    assert_eq!(
        name, "Atomic Account",
        "the rename must roll back with the archive"
    );
    assert_eq!(archived_at, None);
}

// ============================================================================
// debt_transaction_service: create_debt_transaction / update_expense_details
// ============================================================================

#[tokio::test]
async fn create_debt_transaction_leaves_nothing_when_the_split_fails() {
    let f = fixture();
    let result = {
        let _fail = InjectedWriteFailure::new(
            &f.pool,
            "INSERT",
            "transaction_splits",
            &format!("NEW.person_id = '{}'", f.person_id),
        );
        debt_transaction_service::create_debt_transaction(
            &f.pool,
            f.user_id,
            debt_request(&f, -45.0),
        )
        .await
    };

    assert!(result.is_err(), "the injected failure must surface");
    assert_eq!(
        count_user_transactions(&f.pool, f.user_id),
        0,
        "no debt transaction may be left without its split"
    );
    let mut conn = f.pool.get().unwrap();
    let debt_accounts: i64 = accounts::table
        .filter(accounts::user_id.eq(f.user_id))
        .filter(accounts::type_.eq(master_of_coin_backend::types::AccountType::Debt))
        .count()
        .get_result(&mut conn)
        .unwrap();
    assert_eq!(
        debt_accounts, 0,
        "the lazily created DEBT account rolls back too"
    );
}

#[tokio::test]
async fn update_expense_details_changes_nothing_when_the_split_update_fails() {
    let f = fixture();
    let created = debt_transaction_service::create_debt_transaction(
        &f.pool,
        f.user_id,
        debt_request(&f, -40.0),
    )
    .await
    .unwrap();
    let request: UpdateExpenseDetailsRequest = serde_json::from_value(serde_json::json!({
        "total_cost": 90.0,
        "expense_participants": [
            {"name": "Me", "external_user_id": null, "paid_share": "0.00", "owed_share": "30.00"},
            {"name": "Atomic Friend", "external_user_id": "77", "paid_share": "90.00", "owed_share": "60.00"},
        ],
    }))
    .unwrap();

    let result = {
        let _fail = InjectedWriteFailure::new(
            &f.pool,
            "UPDATE",
            "transaction_splits",
            &format!("OLD.person_id = '{}'", f.person_id),
        );
        debt_transaction_service::update_expense_details(&f.pool, f.user_id, created.id, request)
            .await
    };

    assert!(result.is_err(), "the injected failure must surface");
    let mut conn = f.pool.get().unwrap();
    let amount: BigDecimal = transactions::table
        .find(created.id)
        .select(transactions::amount)
        .first(&mut conn)
        .unwrap();
    assert_eq!(
        amount,
        BigDecimal::from_str("-40.00").unwrap(),
        "the transaction amount must roll back with the split"
    );
    let total_cost: BigDecimal = debt_transaction_metadata::table
        .filter(debt_transaction_metadata::transaction_id.eq(created.id))
        .select(debt_transaction_metadata::total_cost)
        .first(&mut conn)
        .unwrap();
    assert_eq!(
        total_cost,
        BigDecimal::from_str("40.00").unwrap(),
        "the metadata must roll back with the split"
    );
}

// ============================================================================
// debt_service: settle_debt
// ============================================================================

#[tokio::test]
async fn settle_debt_leaves_no_settlement_when_the_split_fails() {
    let f = fixture();
    debt_transaction_service::create_debt_transaction(&f.pool, f.user_id, debt_request(&f, -20.0))
        .await
        .unwrap();
    let before = count_user_transactions(&f.pool, f.user_id);

    let result = {
        let _fail = InjectedWriteFailure::new(
            &f.pool,
            "INSERT",
            "transaction_splits",
            &format!("NEW.person_id = '{}'", f.person_id),
        );
        debt_service::settle_debt(&f.pool, f.person_id, f.user_id, 20.0, f.account_id).await
    };

    assert!(result.is_err(), "the injected failure must surface");
    assert_eq!(
        count_user_transactions(&f.pool, f.user_id),
        before,
        "no settlement may be left that moved money without reducing the debt"
    );
    let debt = debt_service::calculate_debt_for_person(&f.pool, f.person_id, f.user_id)
        .await
        .unwrap();
    assert_eq!(BigDecimal::from_str(&debt).unwrap(), BigDecimal::from(-20));
}
