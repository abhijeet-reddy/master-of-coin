//! Integration tests for the drift detection classify() function.
//!
//! Tests the core classification logic with constructed data — no external API
//! calls or database needed. These tests verify:
//! - All synced scenario
//! - Drifted items scenario
//! - Missing on external scenario
//! - Missing on local scenario
//! - Unmapped users scenario
//! - Count invariants hold

use bigdecimal::BigDecimal;
use chrono::Utc;
use master_of_coin_backend::models::debt_transaction_metadata::ExpenseParticipantInput;
use master_of_coin_backend::models::drift_detection::DriftReport;
use master_of_coin_backend::models::drift_detection::{LocalSplitRow, LocalTransactionGroup};
use master_of_coin_backend::services::drift_detection_service::classify;
use master_of_coin_backend::services::split_comparison::DebtDetails;
use master_of_coin_backend::services::split_provider::{
    ExternalExpenseDetail, ExternalExpenseUser,
};
use master_of_coin_backend::types::{CurrencyCode, SplitProviderType};
use std::collections::HashMap;
use std::str::FromStr;
use uuid::Uuid;

// ============================================================================
// Helpers
// ============================================================================

/// Build a local transaction group with one split that has a sync record.
fn make_local_txn(
    title: &str,
    amount: &str,
    person_name: &str,
    external_user_id: &str,
    split_amount: &str,
    external_expense_id: Option<&str>,
) -> LocalTransactionGroup {
    LocalTransactionGroup {
        transaction_id: Uuid::new_v4(),
        transaction_title: title.to_string(),
        transaction_amount: BigDecimal::from_str(amount).unwrap(),
        transaction_date: Utc::now(),
        currency: CurrencyCode::Usd,
        debt: None,
        is_payment: false,
        splits: vec![LocalSplitRow {
            _split_id: Uuid::new_v4(),
            person_name: person_name.to_string(),
            split_amount: BigDecimal::from_str(split_amount).unwrap(),
            external_user_id: external_user_id.to_string(),
            provider_type: SplitProviderType::Splitwise,
            external_expense_id: external_expense_id.map(|s| s.to_string()),
            _sync_status: external_expense_id.map(|_| "synced".to_string()),
        }],
    }
}

/// Build an external expense with specified users.
fn make_external_expense(
    expense_id: &str,
    description: &str,
    cost: &str,
    users: Vec<ExternalExpenseUser>,
) -> ExternalExpenseDetail {
    ExternalExpenseDetail {
        external_expense_id: expense_id.to_string(),
        description: description.to_string(),
        cost: cost.to_string(),
        currency_code: "USD".to_string(),
        date: "2026-01-15".to_string(),
        users,
        provider_type: SplitProviderType::Splitwise,
    }
}

/// Build an external expense user.
fn make_ext_user(
    user_id: &str,
    first_name: &str,
    last_name: &str,
    paid_share: &str,
    owed_share: &str,
) -> ExternalExpenseUser {
    ExternalExpenseUser {
        external_user_id: user_id.to_string(),
        first_name: first_name.to_string(),
        last_name: last_name.to_string(),
        paid_share: paid_share.to_string(),
        owed_share: owed_share.to_string(),
    }
}

// ============================================================================
// Tests
// ============================================================================

/// All local transactions have matching external expenses with identical splits → all synced.
#[test]
fn test_classify_all_synced() {
    // Local: transaction of -100, split of 50 to Alice (ext user "111")
    // Payer (current user "999") owes 50
    let local = vec![make_local_txn(
        "Dinner",
        "-100.00",
        "Alice",
        "111",
        "50.00",
        Some("ext_1"),
    )];

    // External: expense ext_1 with cost 100, Alice owes 50, current user owes 50
    let external = vec![make_external_expense(
        "ext_1",
        "Dinner",
        "100.00",
        vec![
            make_ext_user("111", "Alice", "Smith", "0.00", "50.00"),
            make_ext_user("999", "You", "", "100.00", "50.00"),
        ],
    )];

    let mut mapping = HashMap::new();
    mapping.insert("111".to_string(), "Alice".to_string());

    let report = classify(&local, &external, &mapping, &["999".to_string()]);

    assert_eq!(report.summary.synced, 1);
    assert_eq!(report.summary.drifted, 0);
    assert_eq!(report.summary.missing_on_external, 0);
    assert_eq!(report.summary.missing_on_local, 0);
}

/// Linked pair with different amounts → shows as drifted.
#[test]
fn test_classify_drifted() {
    // Local: split of 50 to Alice
    let local = vec![make_local_txn(
        "Dinner",
        "-100.00",
        "Alice",
        "111",
        "50.00",
        Some("ext_1"),
    )];

    // External: Alice owes 30 (different from local 50) → drifted
    let external = vec![make_external_expense(
        "ext_1",
        "Dinner",
        "100.00",
        vec![
            make_ext_user("111", "Alice", "Smith", "0.00", "30.00"),
            make_ext_user("999", "You", "", "100.00", "70.00"),
        ],
    )];

    let mut mapping = HashMap::new();
    mapping.insert("111".to_string(), "Alice".to_string());

    let report = classify(&local, &external, &mapping, &["999".to_string()]);

    assert_eq!(report.summary.synced, 0);
    assert_eq!(report.summary.drifted, 1);
    assert_eq!(report.summary.missing_on_external, 0);
    assert_eq!(report.summary.missing_on_local, 0);
    assert_eq!(report.drifted.len(), 1);
    assert_eq!(report.drifted[0].external_expense_id, "ext_1");
}

/// Local transaction with no sync record → missing on external.
#[test]
fn test_classify_missing_on_external() {
    // Local: no external_expense_id (no sync record)
    let local = vec![make_local_txn(
        "Groceries",
        "-80.00",
        "Bob",
        "222",
        "40.00",
        None, // No sync record
    )];

    let external: Vec<ExternalExpenseDetail> = vec![];

    let mut mapping = HashMap::new();
    mapping.insert("222".to_string(), "Bob".to_string());

    let report = classify(&local, &external, &mapping, &["999".to_string()]);

    assert_eq!(report.summary.synced, 0);
    assert_eq!(report.summary.drifted, 0);
    assert_eq!(report.summary.missing_on_external, 1);
    assert_eq!(report.summary.missing_on_local, 0);
    assert_eq!(report.missing_on_external.len(), 1);
    assert_eq!(report.missing_on_external[0].transaction_title, "Groceries");
}

/// External expense with no matching sync record → missing on local.
#[test]
fn test_classify_missing_on_local() {
    let local: Vec<LocalTransactionGroup> = vec![];

    // External expense that has no local match
    let external = vec![make_external_expense(
        "ext_99",
        "Taxi",
        "30.00",
        vec![
            make_ext_user("111", "Alice", "Smith", "30.00", "15.00"),
            make_ext_user("999", "You", "", "0.00", "15.00"),
        ],
    )];

    let mut mapping = HashMap::new();
    mapping.insert("111".to_string(), "Alice".to_string());

    let report = classify(&local, &external, &mapping, &["999".to_string()]);

    assert_eq!(report.summary.synced, 0);
    assert_eq!(report.summary.drifted, 0);
    assert_eq!(report.summary.missing_on_external, 0);
    assert_eq!(report.summary.missing_on_local, 1);
    assert_eq!(report.missing_on_local.len(), 1);
    assert_eq!(report.missing_on_local[0].external_expense_id, "ext_99");
    assert_eq!(report.missing_on_local[0].description, "Taxi");
}

/// External expense with user not in mapping → unmapped_users populated.
#[test]
fn test_classify_unmapped_users() {
    let local: Vec<LocalTransactionGroup> = vec![];

    // External expense with user "333" (Charlie) who has no local mapping
    let external = vec![make_external_expense(
        "ext_50",
        "Movie",
        "45.00",
        vec![
            make_ext_user("111", "Alice", "Smith", "45.00", "15.00"),
            make_ext_user("333", "Charlie", "Brown", "0.00", "15.00"),
            make_ext_user("999", "You", "", "0.00", "15.00"),
        ],
    )];

    // Only Alice is mapped; Charlie is NOT
    let mut mapping = HashMap::new();
    mapping.insert("111".to_string(), "Alice".to_string());

    let report = classify(&local, &external, &mapping, &["999".to_string()]);

    assert_eq!(report.summary.missing_on_local, 1);
    assert_eq!(report.missing_on_local.len(), 1);

    let missing = &report.missing_on_local[0];
    assert_eq!(missing.unmapped_users.len(), 1);
    assert_eq!(missing.unmapped_users[0].external_user_id, "333");
    assert_eq!(missing.unmapped_users[0].first_name, "Charlie");
    assert_eq!(missing.unmapped_users[0].last_name, "Brown");
}

/// Verify count invariants:
/// total_local = synced + drifted + missing_on_external
/// total_external = synced + drifted + missing_on_local
#[test]
fn test_classify_count_invariants() {
    // Mix of all categories:
    // 1 synced, 1 drifted, 1 missing_on_external, 2 missing_on_local

    // Synced: local txn linked to ext_1, amounts match
    let synced_txn = make_local_txn("Synced", "-60.00", "Alice", "111", "30.00", Some("ext_1"));

    // Drifted: local txn linked to ext_2, amounts differ
    let drifted_txn = make_local_txn("Drifted", "-80.00", "Bob", "222", "40.00", Some("ext_2"));

    // Missing on external: local txn with no sync record
    let missing_ext_txn = make_local_txn("NoSync", "-50.00", "Alice", "111", "25.00", None);

    let local = vec![synced_txn, drifted_txn, missing_ext_txn];

    // External expenses:
    // ext_1 matches synced_txn (Alice owes 30, current user owes 30)
    // ext_2 matches drifted_txn but with different amount (Bob owes 50 instead of 40)
    // ext_3 and ext_4 are unmatched → missing on local
    let external = vec![
        make_external_expense(
            "ext_1",
            "Synced",
            "60.00",
            vec![
                make_ext_user("111", "Alice", "Smith", "0.00", "30.00"),
                make_ext_user("999", "You", "", "60.00", "30.00"),
            ],
        ),
        make_external_expense(
            "ext_2",
            "Drifted",
            "80.00",
            vec![
                make_ext_user("222", "Bob", "Jones", "0.00", "50.00"), // 50 != 40 → drifted
                make_ext_user("999", "You", "", "80.00", "30.00"),
            ],
        ),
        make_external_expense(
            "ext_3",
            "Unmatched 1",
            "20.00",
            vec![
                make_ext_user("111", "Alice", "Smith", "20.00", "10.00"),
                make_ext_user("999", "You", "", "0.00", "10.00"),
            ],
        ),
        make_external_expense(
            "ext_4",
            "Unmatched 2",
            "15.00",
            vec![
                make_ext_user("222", "Bob", "Jones", "15.00", "7.50"),
                make_ext_user("999", "You", "", "0.00", "7.50"),
            ],
        ),
    ];

    let mut mapping = HashMap::new();
    mapping.insert("111".to_string(), "Alice".to_string());
    mapping.insert("222".to_string(), "Bob".to_string());

    let report = classify(&local, &external, &mapping, &["999".to_string()]);

    // Verify individual counts
    assert_eq!(report.summary.synced, 1, "Should have 1 synced");
    assert_eq!(report.summary.drifted, 1, "Should have 1 drifted");
    assert_eq!(
        report.summary.missing_on_external, 1,
        "Should have 1 missing on external"
    );
    assert_eq!(
        report.summary.missing_on_local, 2,
        "Should have 2 missing on local"
    );

    // Verify invariant: total_local = synced + drifted + missing_on_external
    let expected_total_local =
        report.summary.synced + report.summary.drifted + report.summary.missing_on_external;
    assert_eq!(
        report.summary.total_local, expected_total_local,
        "Invariant: total_local = synced + drifted + missing_on_external ({} != {})",
        report.summary.total_local, expected_total_local
    );
    assert_eq!(report.summary.total_local, 3);

    // Verify invariant: total_external = synced + drifted + missing_on_local
    let expected_total_external =
        report.summary.synced + report.summary.drifted + report.summary.missing_on_local;
    assert_eq!(
        report.summary.total_external, expected_total_external,
        "Invariant: total_external = synced + drifted + missing_on_local ({} != {})",
        report.summary.total_external, expected_total_external
    );
    assert_eq!(report.summary.total_external, 4);
}

// ============================================================================
// Who paid, and in which currency (#327)
// ============================================================================

/// `(user, paid, owes)`. The user is "999" and the friend "111".
type Shares<'a> = &'a [(&'a str, &'a str, &'a str)];

fn check(local: LocalTransactionGroup, cost: &str, currency: &str, users: Shares) -> DriftReport {
    let users = users
        .iter()
        .map(|(id, paid, owed)| make_ext_user(id, "User", id, paid, owed))
        .collect();
    let mut expense = make_external_expense("ext_1", "Dinner", cost, users);
    expense.currency_code = currency.to_string();
    let mapping = HashMap::from([("111".to_string(), "Alice".to_string())]);
    classify(&[local], &[expense], &mapping, &["999".to_string()])
}

fn is_synced(local: LocalTransactionGroup, cost: &str, users: Shares) -> bool {
    let report = check(local, cost, "USD", users);
    assert_eq!(report.summary.synced + report.summary.drifted, 1);
    report.summary.synced == 1
}

fn split(amount: &str, share: &str) -> LocalTransactionGroup {
    make_local_txn("Dinner", amount, "Alice", "111", share, Some("ext_1"))
}

/// Someone else paid; the user owes `share`.
fn debt(share: &str, total: &str, participants: Option<Shares>) -> LocalTransactionGroup {
    let mut local = split(share, share);
    local.debt = Some(DebtDetails {
        total_cost: BigDecimal::from_str(total).unwrap(),
        participants: participants.map(|people| {
            people
                .iter()
                .map(|(id, paid, owed)| ExpenseParticipantInput {
                    name: format!("Person {id}"),
                    external_user_id: (!id.is_empty()).then(|| id.to_string()),
                    paid_share: paid.to_string(),
                    owed_share: owed.to_string(),
                })
                .collect()
        }),
    });
    local
}

#[test]
fn test_classify_a_repayment_by_who_paid_it() {
    let repaid = || split("100.00", "-100.00");
    let as_sent = [("111", "100.0", "0.0"), ("999", "0.0", "100.0")];
    assert!(is_synced(repaid(), "100.0", &as_sent));

    let less = [("111", "90.00", "0.00"), ("999", "0.00", "90.00")];
    assert!(!is_synced(repaid(), "90.00", &less));
    // As if the user had paid the friend.
    let reversed = [("111", "0.00", "100.00"), ("999", "100.00", "0.00")];
    assert!(!is_synced(repaid(), "100.00", &reversed));
}

#[test]
fn test_classify_an_expense_with_payer_and_debtor_swapped_as_drifted() {
    let expense = || split("-100.00", "50.00");
    let as_sent = [("999", "100.00", "50.00"), ("111", "0.00", "50.00")];
    assert!(is_synced(expense(), "100.00", &as_sent));

    let swapped = [("999", "0.00", "50.00"), ("111", "100.00", "50.00")];
    assert!(!is_synced(expense(), "100.00", &swapped));
    // The friend owes the same, but the whole expense grew.
    let grown = [("999", "120.00", "70.00"), ("111", "0.00", "50.00")];
    assert!(!is_synced(expense(), "120.00", &grown));
}

#[test]
fn test_classify_a_debt_with_its_participants() {
    let people = [
        ("999", "0.00", "33.33"),
        ("111", "100.00", "33.34"),
        ("222", "0.00", "33.33"),
    ];
    let local = || debt("-33.33", "100.00", Some(&people));
    assert!(is_synced(local(), "100.0", &people));

    // The user's share changed.
    let mine = [
        ("999", "0.00", "40.00"),
        ("111", "100.00", "26.67"),
        ("222", "0.00", "33.33"),
    ];
    assert!(!is_synced(local(), "100.00", &mine));
    // The friend did not pay after all.
    let user_paid = [
        ("999", "100.00", "33.33"),
        ("111", "0.00", "33.34"),
        ("222", "0.00", "33.33"),
    ];
    assert!(!is_synced(local(), "100.00", &user_paid));
    // The amount was edited here and the stored participants were not.
    let edited = debt("-40.00", "100.00", Some(&people));
    assert!(!is_synced(edited, "100.00", &people));
}

/// The user's own entry can be stored without an id.
#[test]
fn test_classify_a_debt_whose_participants_do_not_name_the_user() {
    let stored = [("", "0.00", "50.00"), ("111", "100.01", "50.01")];
    let local = || debt("-50.00", "100.01", Some(&stored));
    let same = [("999", "0.00", "50.00"), ("111", "100.01", "50.01")];
    assert!(is_synced(local(), "100.01", &same));

    let other = [("999", "0.00", "50.01"), ("111", "100.01", "50.00")];
    let report = check(local(), "100.01", "USD", &other);
    assert_eq!(report.summary.drifted, 1);
    let shares: Vec<_> = report.drifted[0]
        .local_splits
        .iter()
        .map(|s| (s.person_name.as_str(), s.owed_share.as_str()))
        .collect();
    assert_eq!(shares, [("Alice", "50.01"), ("Person ", "50.00")]);
}

/// Only the user's share is stored: the provider may hold a larger expense around it.
#[test]
fn test_classify_a_debt_without_participants() {
    let local = || debt("-50.00", "0", None);
    let simple = [("111", "50.00", "0.00"), ("999", "0.00", "50.00")];
    assert!(is_synced(local(), "50.00", &simple));
    let larger = [
        ("111", "150.00", "50.00"),
        ("222", "0.00", "50.00"),
        ("999", "0.00", "50.00"),
    ];
    assert!(is_synced(local(), "150.00", &larger));

    let other_share = [("111", "100.00", "40.00"), ("999", "0.00", "60.00")];
    assert!(!is_synced(local(), "100.00", &other_share));
    let someone_else_paid = [("222", "50.00", "0.00"), ("999", "0.00", "50.00")];
    assert!(!is_synced(local(), "50.00", &someone_else_paid));
    let reversed = [("999", "50.00", "0.00"), ("111", "0.00", "50.00")];
    assert!(!is_synced(local(), "50.00", &reversed));
}

/// `(user, paid, owes)` of the user's own share in the only drifted item.
fn own_share(report: &DriftReport) -> (&str, &str, &str) {
    assert_eq!(report.summary.drifted, 1);
    let own = report.drifted[0].own_share.as_ref().unwrap();
    (&own.external_user_id, &own.paid_share, &own.owed_share)
}

/// The user has no split of their own: their share is what is left of the total (#331).
#[test]
fn test_classify_shows_the_users_own_share_of_a_drifted_item() {
    let grown = [("111", "0.0", "60"), ("999", "120.0", "60.0")];
    let report = check(split("-101.00", "50.50"), "120.0", "USD", &grown);
    assert_eq!(own_share(&report), ("999", "101.00", "50.50"));
    // It is not one of the people of the splits.
    let people = &report.drifted[0].local_splits;
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].person_name, "Alice");

    let less = [("111", "90.00", "0.00"), ("999", "0.00", "90.00")];
    let report = check(split("100.00", "-100.00"), "90.00", "USD", &less);
    assert_eq!(own_share(&report), ("999", "0.00", "100.00"));
}

/// The transaction's amount is the user's share, also when the participants are older.
#[test]
fn test_classify_shows_the_users_own_share_of_a_drifted_debt() {
    let people = [("999", "0.00", "50.00"), ("111", "100.00", "50.00")];
    let changed = [("999", "0.00", "60.00"), ("111", "100.00", "40.00")];
    let report = check(
        debt("-50.00", "100.00", Some(&people)),
        "100.00",
        "USD",
        &changed,
    );
    assert_eq!(own_share(&report), ("999", "0.00", "50.00"));

    let edited = debt("-40.00", "100.00", Some(&people));
    let report = check(edited, "100.00", "USD", &people);
    assert_eq!(own_share(&report), ("999", "0.00", "40.00"));

    let report = check(debt("-50.00", "0", None), "100.00", "USD", &changed);
    assert_eq!(own_share(&report), ("999", "0.00", "50.00"));
}

#[test]
fn test_classify_another_currency_as_drifted() {
    let as_sent: Shares = &[("999", "100.00", "50.00"), ("111", "0.00", "50.00")];
    let report = check(split("-100.00", "50.00"), "100.00", "EUR", as_sent);
    assert_eq!(report.summary.drifted, 1);
    let item = &report.drifted[0];
    assert_eq!(item.local_currency.as_deref(), Some("USD"));
    assert_eq!(item.external_currency.as_deref(), Some("EUR"));
}

/// An item that was never sent shows the direction as well.
#[test]
fn test_classify_shows_the_direction_of_a_missing_repayment() {
    let mut local = split("100.00", "-100.00");
    local.splits[0].external_expense_id = None;
    let report = classify(&[local], &[], &HashMap::new(), &["999".to_string()]);
    let share = &report.missing_on_external[0].splits[0];
    assert_eq!(share.paid_share.as_deref(), Some("100.00"));
    assert_eq!(share.owed_share, "0.00");
}

// ============================================================================
// One transaction on two providers (#340)
// ============================================================================

use SplitProviderType::{SplitPro, Splitwise};

/// 45.00 split equally with Arya on Splitwise and Bran on SplitPro.
fn split_across(arya_expense: Option<&str>, bran_expense: Option<&str>) -> LocalTransactionGroup {
    let mut local = make_local_txn("Dinner", "-45.00", "Arya", "111", "15.00", arya_expense);
    let mut bran = make_local_txn("Dinner", "-45.00", "Bran", "222", "15.00", bran_expense);
    bran.splits[0].provider_type = SplitPro;
    local.splits.append(&mut bran.splits);
    local
}

/// What a provider holds of it: the user (999 on Splitwise, 888 on SplitPro) and one friend.
fn part_on(provider: SplitProviderType, id: &str, friend_owes: &str) -> ExternalExpenseDetail {
    let (me, friend) = match provider {
        Splitwise => ("999", "111"),
        SplitPro => ("888", "222"),
    };
    let i_owe = BigDecimal::from(45) - BigDecimal::from_str(friend_owes).unwrap();
    let users = vec![
        make_ext_user(me, "You", "", "45.00", &i_owe.to_string()),
        make_ext_user(friend, "Friend", "", "0.00", friend_owes),
    ];
    let mut expense = make_external_expense(id, "Dinner", "45.00", users);
    expense.provider_type = provider;
    expense
}

/// Checks it with the splits, and the expenses, in either order: the report must not change.
fn check_across(local: LocalTransactionGroup, external: &[ExternalExpenseDetail]) -> DriftReport {
    let owner_ids = ["999".to_string(), "888".to_string()];
    let report = classify(&[local.clone()], external, &HashMap::new(), &owner_ids);
    let mut turned = local;
    turned.splits.reverse();
    let external: Vec<_> = external.iter().rev().cloned().collect();
    let again = classify(&[turned], &external, &HashMap::new(), &owner_ids);
    assert_eq!(
        serde_json::to_value(&report).unwrap(),
        serde_json::to_value(&again).unwrap()
    );

    let s = &report.summary;
    assert_eq!(s.total_local, s.synced + s.drifted + s.missing_on_external);
    assert_eq!(s.total_external, s.synced + s.drifted + s.missing_on_local);
    assert_eq!(s.total_external, external.len() as i64);
    report
}

/// Synced, drifted, missing on the provider, missing here.
fn counts(report: &DriftReport) -> [i64; 4] {
    let s = &report.summary;
    [
        s.synced,
        s.drifted,
        s.missing_on_external,
        s.missing_on_local,
    ]
}

#[test]
fn test_classify_a_transaction_correct_on_two_providers_as_synced() {
    // The two ids can also be equal, because each provider has its own.
    for (on_splitwise, on_splitpro) in [("sw_1", "sp_1"), ("1", "1")] {
        let report = check_across(
            split_across(Some(on_splitwise), Some(on_splitpro)),
            &[
                part_on(Splitwise, on_splitwise, "15.00"),
                part_on(SplitPro, on_splitpro, "15.00"),
            ],
        );
        assert_eq!(counts(&report), [2, 0, 0, 0]);
    }
}

#[test]
fn test_classify_only_the_provider_that_differs_as_drifted() {
    for (provider, friend) in [(Splitwise, "Arya"), (SplitPro, "Bran")] {
        let owes = |p| if p == provider { "20.00" } else { "15.00" };
        let report = check_across(
            split_across(Some("1"), Some("1")),
            &[
                part_on(Splitwise, "1", owes(Splitwise)),
                part_on(SplitPro, "1", owes(SplitPro)),
            ],
        );
        assert_eq!(counts(&report), [1, 1, 0, 0]);
        let item = &report.drifted[0];
        assert_eq!(item.provider_type, provider);
        // Only the friend who is there, and the user's share is the rest of the total.
        assert_eq!(item.local_splits.len(), 1);
        assert_eq!(item.local_splits[0].person_name, friend);
        let own = item.own_share.as_ref().unwrap();
        assert_eq!((&*own.paid_share, &*own.owed_share), ("45.00", "30.00"));
    }
}

#[test]
fn test_classify_only_the_provider_without_the_expense_as_missing() {
    let external = [part_on(Splitwise, "sw_1", "15.00")];
    // Deleted there, or never sent.
    for on_splitpro in [Some("sp_1"), None] {
        let report = check_across(split_across(Some("sw_1"), on_splitpro), &external);
        assert_eq!(counts(&report), [1, 0, 1, 0]);
        let item = &report.missing_on_external[0];
        assert_eq!(item.provider_type, Some(SplitPro));
        assert_eq!(item.splits.len(), 1);
        assert_eq!(item.splits[0].person_name, "Bran");
    }

    let report = check_across(split_across(None, None), &[]);
    let missing_on: Vec<_> = report
        .missing_on_external
        .iter()
        .map(|item| item.provider_type.unwrap())
        .collect();
    assert_eq!(missing_on, [Splitwise, SplitPro]);
}

/// The people of an expense include the user, who has another id on each provider (#354).
#[test]
fn test_classify_names_the_user_on_an_expense_missing_locally() {
    let mut local = split_across(None, None);
    local.splits.truncate(1);
    for (provider, me) in [(Splitwise, "999"), (SplitPro, "888")] {
        let report = check_across(local.clone(), &[part_on(provider, "1", "15.00")]);
        let item = &report.missing_on_local[0];
        assert_eq!(item.own_external_user_id.as_deref(), Some(me));
        assert_eq!(item.users.len(), 2);
    }

    // A report from before the user was named can still be read.
    let report = check_across(local, &[part_on(Splitwise, "1", "15.00")]);
    let mut stored = serde_json::to_value(&report).unwrap();
    let item = stored["missing_on_local"][0].as_object_mut().unwrap();
    item.remove("own_external_user_id").unwrap();
    let older: DriftReport = serde_json::from_value(stored).unwrap();
    assert_eq!(older.missing_on_local[0].own_external_user_id, None);
}

/// Another provider's expense with the id of a deleted one is not the linked expense.
#[test]
fn test_classify_does_not_match_an_id_of_the_other_provider() {
    let mut local = split_across(Some("1"), None);
    local.splits.truncate(1);
    let report = check_across(local, &[part_on(SplitPro, "1", "15.00")]);
    assert_eq!(counts(&report), [0, 0, 1, 1]);
    // Only a transaction on several providers needs the name of one.
    assert_eq!(report.missing_on_external[0].provider_type, None);
}
