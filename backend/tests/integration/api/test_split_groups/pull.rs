//! Pulling a linked expense over a transaction (#339).
//!
//! Who paid decides the signs. A pull writes everything or nothing, and what it wrote is
//! what a drift check then calls synced. Every case goes through the bulk sync, as a pull
//! from the drift report does, and is judged by the account's balance and the person's debt.
//!
//! Importing an expense that isn't here yet follows the same signs (#345).

use super::drift::{BOTH, DATE, add_debt, add_split, check, counts, fixture, set_shares};
use super::*;
use master_of_coin_backend::models::Transaction;
use master_of_coin_backend::repositories;
use master_of_coin_backend::schema::debt_transaction_metadata;
use master_of_coin_backend::services::debt_service;

/// Everything a pull can change, with the figures the user sees.
#[derive(Debug, PartialEq)]
struct State {
    amount: BigDecimal,
    split: BigDecimal,
    balance: BigDecimal,
    debt: BigDecimal,
    details: Option<(BigDecimal, Option<serde_json::Value>)>,
    record: (Option<String>, String, Option<String>),
    updated_at: DateTime<Utc>,
}

impl State {
    /// Amount, split, account balance, and what the person owes the user.
    fn figures(&self) -> [String; 4] {
        [&self.amount, &self.split, &self.balance, &self.debt].map(|n| format!("{n:.2}"))
    }
}

async fn state(fx: &GroupFixture, id: Uuid) -> State {
    let (transaction, details) = {
        let mut conn = fx.pool.get().unwrap();
        let transaction: Transaction = transactions::table.find(id).first(&mut conn).unwrap();
        let details = debt_transaction_metadata::table
            .filter(debt_transaction_metadata::transaction_id.eq(id))
            .select((
                debt_transaction_metadata::total_cost,
                debt_transaction_metadata::expense_participants,
            ))
            .first(&mut conn)
            .optional()
            .unwrap();
        (transaction, details)
    };
    let balance = repositories::account::calculate_balance(&fx.pool, transaction.account_id)
        .await
        .unwrap();
    let debt = debt_service::balance_with(&fx.pool, fx.person_ids[0])
        .await
        .unwrap();
    let record = record_for(fx, id, fx.person_ids[0], fx.provider_id).expect("a sync record");
    State {
        amount: transaction.amount,
        split: stored_splits(&fx.pool, id).remove(0).1,
        balance,
        debt: debt.debts.iter().map(|d| dec(&d.net)).sum(),
        details,
        record: (
            record.external_expense_id,
            record.sync_status,
            record.last_error,
        ),
        updated_at: transaction.updated_at,
    }
}

/// Change the transaction's expense on the provider, behind MOC's back.
fn change(fx: &GroupFixture, id: Uuid, change: impl FnOnce(&mut ExternalExpenseDetail)) {
    let expense_id = fx.linked_expense_id(id).unwrap();
    let mut expense = fx
        .stub
        .expenses()
        .into_iter()
        .find(|e| e.external_expense_id == expense_id)
        .unwrap();
    fx.stub.take_expense(&expense_id);
    change(&mut expense);
    fx.stub.seed_expense(expense);
}

/// Set the cost and `(user, paid, owes)`, where the user is `me` or `friend`.
fn set_expense(fx: &GroupFixture, id: Uuid, cost: &str, shares: [(&str, &str); 2]) {
    let [me, friend] = shares;
    change(fx, id, |expense| {
        expense.cost = cost.to_string();
        set_shares(expense, &fx.payer_external_id, me.0, me.1);
        set_shares(expense, &fx.member_external_ids[0], friend.0, friend.1);
    });
}

/// Pull as the drift report does. The error is the text its result shows.
async fn pull(fx: &GroupFixture, id: Uuid) -> Result<(), String> {
    let item = bulk_pull(&fx.linked_expense_id(id).unwrap());
    let mut report = execute_bulk_sync(&fx.service, &fx.pool, fx.user_id, vec![item]).await;
    let item = report.items.remove(0);
    match item.error {
        Some(error) => Err(error),
        None => {
            assert_eq!(item.transaction_id, Some(id));
            Ok(())
        }
    }
}

async fn synced(fx: &GroupFixture, amount: &str, split: &str) -> Uuid {
    let id = add_split(fx, amount, split);
    fx.service.sync_transaction(id).await.unwrap();
    id
}

async fn synced_debt(fx: &GroupFixture, amount: f64, total: f64, shares: &[(&str, &str)]) -> Uuid {
    let id = add_debt(fx, amount, total, Some(shares)).await;
    fx.service.sync_transaction(id).await.unwrap();
    id
}

#[tokio::test]
async fn test_pulling_an_unchanged_expense_changes_nothing() {
    for provider in BOTH {
        for (amount, split) in [
            ("100.00", "-100.00"),
            ("33.33", "-33.33"),
            ("-100.00", "50.00"),
        ] {
            let fx = fixture(provider);
            let id = synced(&fx, amount, split).await;
            let before = state(&fx, id).await;
            assert_eq!(before.figures(), [amount, split, amount, split]);

            pull(&fx, id).await.unwrap();

            assert_eq!(state(&fx, id).await, before, "{provider} {amount}");
        }
        let fx = fixture(provider);
        let thirds = [("0.00", "33.33"), ("100.00", "33.34"), ("0.00", "33.33")];
        let id = synced_debt(&fx, -33.33, 100.0, &thirds).await;
        let before = state(&fx, id).await;

        pull(&fx, id).await.unwrap();

        assert_eq!(state(&fx, id).await, before, "{provider} debt");
    }
}

#[tokio::test]
async fn test_pulling_a_changed_repayment_keeps_its_signs() {
    for provider in BOTH {
        let fx = fixture(provider);
        let id = synced(&fx, "100.00", "-100.00").await;
        set_expense(&fx, id, "90.00", [("0.00", "90.00"), ("90.00", "0.00")]);

        pull(&fx, id).await.unwrap();

        let after = state(&fx, id).await;
        assert_eq!(after.figures(), ["90.00", "-90.00", "90.00", "-90.00"]);
        assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0], "{provider}");
    }
}

#[tokio::test]
async fn test_pulling_a_changed_expense_takes_its_cost_and_shares() {
    for provider in BOTH {
        let fx = fixture(provider);
        let id = synced(&fx, "-100.00", "50.00").await;
        set_expense(&fx, id, "120.0", [("120.0", "45.5"), ("0.0", "74.5")]);

        pull(&fx, id).await.unwrap();

        let after = state(&fx, id).await;
        assert_eq!(after.figures(), ["-120.00", "74.50", "-120.00", "74.50"]);
        assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0], "{provider}");
    }
}

/// The direction comes from the expense, also when it was recorded the wrong way here.
#[tokio::test]
async fn test_pulling_an_expense_turned_into_a_repayment_turns_the_signs() {
    let fx = fixture(SplitProviderType::Splitwise);
    let id = synced(&fx, "-100.00", "100.00").await;
    set_expense(&fx, id, "100.00", [("0.00", "100.00"), ("100.00", "0.00")]);

    pull(&fx, id).await.unwrap();

    let after = state(&fx, id).await;
    assert_eq!(after.figures(), ["100.00", "-100.00", "100.00", "-100.00"]);
}

#[tokio::test]
async fn test_pulling_a_changed_debt_takes_the_users_own_share() {
    for provider in BOTH {
        let fx = fixture(provider);
        let thirds = [("0.00", "33.33"), ("100.00", "33.34"), ("0.00", "33.33")];
        let id = synced_debt(&fx, -33.33, 100.0, &thirds).await;
        change(&fx, id, |expense| {
            expense.cost = "120.00".to_string();
            set_shares(expense, &fx.payer_external_id, "0.00", "50.00");
            set_shares(expense, &fx.member_external_ids[0], "120.00", "45.00");
            set_shares(expense, &fx.member_external_ids[1], "0.00", "25.00");
            // The provider can list the third person before the user.
            expense.users.reverse();
        });

        pull(&fx, id).await.unwrap();

        let after = state(&fx, id).await;
        assert_eq!(after.figures(), ["-50.00", "-50.00", "-50.00", "-50.00"]);
        let (total, participants) = after.details.unwrap();
        assert_eq!(total, dec("120.00"));
        assert_eq!(participants.unwrap().as_array().unwrap().len(), 3);
        assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0], "{provider}");
    }
}

/// Assert that the pull is refused for `reason` and leaves everything as it was.
async fn assert_refused(fx: &GroupFixture, id: Uuid, reason: &str) {
    let before = state(fx, id).await;
    let error = pull(fx, id).await.expect_err(reason);
    assert!(error.contains(reason), "{reason:?} in {error:?}");
    assert_eq!(state(fx, id).await, before, "{reason}");
}

#[tokio::test]
async fn test_an_expense_a_transaction_cannot_represent_is_refused() {
    let cases = [
        // Two payers.
        (
            "100.00",
            [("40.00", "50.00"), ("60.00", "50.00")],
            "you and someone else both paid",
        ),
        // A bill the friend paid, not money that came in.
        (
            "100.00",
            [("0.00", "50.00"), ("100.00", "50.00")],
            "it isn't a repayment to you",
        ),
        (
            "100.00",
            [("0.00", "50.00"), ("0.00", "50.00")],
            "it doesn't say who paid",
        ),
        (
            "100.00",
            [("90.00", "45.00"), ("0.00", "45.00")],
            "don't add up to its cost",
        ),
        (
            "100.005",
            [("100.005", "50.005"), ("0.00", "50.00")],
            "finer than a cent",
        ),
        (
            "100.00",
            [("100.00", "fifty"), ("0.00", "50.00")],
            "its shares can't be read",
        ),
    ];
    for (amount, split) in [("-100.00", "50.00"), ("100.00", "-100.00")] {
        for (cost, shares, reason) in cases {
            let fx = fixture(SplitProviderType::Splitwise);
            let id = synced(&fx, amount, split).await;
            set_expense(&fx, id, cost, shares);
            assert_refused(&fx, id, reason).await;
        }
    }

    let fx = fixture(SplitProviderType::Splitwise);
    let id = synced(&fx, "-100.00", "50.00").await;
    change(&fx, id, |e| e.currency_code = "USD".to_string());
    assert_refused(&fx, id, "it is in USD and this transaction is in EUR").await;

    let id = synced(&fx, "-70.00", "35.00").await;
    change(&fx, id, |expense| {
        set_shares(expense, &fx.payer_external_id, "70.00", "15.00");
        let mut third = expense.users[0].clone();
        third.external_user_id = "someone-new".to_string();
        third.first_name = "Sansa".to_string();
        third.last_name = String::new();
        third.paid_share = "0.00".to_string();
        third.owed_share = "20.00".to_string();
        expense.users.push(third);
    });
    assert_refused(&fx, id, "Sansa has a share in it and isn't in").await;

    let id = synced(&fx, "-60.00", "30.00").await;
    fx.stub.take_expense(&fx.linked_expense_id(id).unwrap());
    assert_refused(&fx, id, "no longer exists on the split provider").await;
}

#[tokio::test]
async fn test_an_expense_a_debt_cannot_represent_is_refused() {
    let cases = [
        (
            [("100.00", "50.00"), ("0.00", "50.00")],
            "this transaction is one that someone else paid",
        ),
        (
            [("40.00", "50.00"), ("60.00", "50.00")],
            "you and someone else both paid",
        ),
        (
            [("0.00", "0.00"), ("100.00", "100.00")],
            "you have no share in it",
        ),
    ];
    for (shares, reason) in cases {
        let fx = fixture(SplitProviderType::Splitwise);
        let halves = [("0.00", "50.00"), ("100.00", "50.00")];
        let id = synced_debt(&fx, -50.0, 100.0, &halves).await;
        set_expense(&fx, id, "100.00", shares);
        assert_refused(&fx, id, reason).await;
    }

    let fx = fixture(SplitProviderType::Splitwise);
    let thirds = [("0.00", "33.33"), ("100.00", "33.34"), ("0.00", "33.33")];
    let id = synced_debt(&fx, -33.33, 100.0, &thirds).await;
    change(&fx, id, |expense| {
        set_shares(expense, &fx.member_external_ids[0], "0.00", "33.34");
        set_shares(expense, &fx.member_external_ids[1], "100.00", "33.33");
    });
    assert_refused(&fx, id, "paid by someone who isn't on this transaction").await;
}

/// The transaction's row is written first and the sync record last, so a failure of any
/// later write must undo the ones before it.
#[tokio::test]
async fn test_a_failed_write_undoes_the_whole_pull() {
    let fx = fixture(SplitProviderType::Splitwise);
    let id = synced(&fx, "100.00", "-100.00").await;
    set_expense(&fx, id, "90.00", [("0.00", "90.00"), ("90.00", "0.00")]);
    let split = split_id_for(&fx, id, fx.person_ids[0]);
    let before = state(&fx, id).await;
    for (table, column) in [
        ("transaction_splits", "id"),
        ("split_sync_records", "transaction_split_id"),
    ] {
        let failure = InjectedWriteFailure::new(
            &fx.pool,
            "UPDATE",
            table,
            &format!("OLD.{column} = '{split}'"),
        );
        pull(&fx, id).await.expect_err(table);
        drop(failure);
        assert_eq!(state(&fx, id).await, before, "{table}");
    }

    let halves = [("0.00", "50.00"), ("100.00", "50.00")];
    let debt = synced_debt(&fx, -50.0, 100.0, &halves).await;
    set_expense(
        &fx,
        debt,
        "100.00",
        [("0.00", "60.00"), ("100.00", "40.00")],
    );
    let before = state(&fx, debt).await;
    let failure = InjectedWriteFailure::new(
        &fx.pool,
        "UPDATE",
        "debt_transaction_metadata",
        &format!("OLD.transaction_id = '{debt}'"),
    );
    pull(&fx, debt).await.expect_err("debt details");
    drop(failure);
    assert_eq!(state(&fx, debt).await, before);

    pull(&fx, id).await.unwrap();
    pull(&fx, debt).await.unwrap();
    assert_eq!(state(&fx, id).await.amount, dec("90.00"));
    assert_eq!(state(&fx, debt).await.amount, dec("-60.00"));
}

/// An edit does not wait for a pull that is reading the expense. It wins.
#[tokio::test(flavor = "multi_thread")]
async fn test_an_edit_during_the_pull_is_not_overwritten() {
    #[derive(QueryableByName)]
    struct Waiting {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        count: i64,
    }
    let fx = fixture(SplitProviderType::Splitwise);
    let id = synced(&fx, "-100.00", "50.00").await;
    set_expense(&fx, id, "120.00", [("120.00", "60.00"), ("0.00", "60.00")]);
    let expense_id = fx.linked_expense_id(id).unwrap();

    // An open edit holds the row, so the pull reads the old figures and then waits.
    let mut conn = fx.pool.get().unwrap();
    diesel::sql_query("BEGIN").execute(&mut conn).unwrap();
    diesel::update(transactions::table.find(id))
        .set(transactions::amount.eq(dec("-80.00")))
        .execute(&mut conn)
        .unwrap();
    let service = fx.service.clone();
    let running =
        tokio::spawn(async move { service.resolve_mismatch(id, &expense_id, "pull").await });
    let mut waiting = 0;
    for _ in 0..200 {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        waiting = diesel::sql_query(
            "SELECT count(*) AS count FROM pg_locks \
             WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid))",
        )
        .get_result::<Waiting>(&mut conn)
        .unwrap()
        .count;
        if waiting > 0 {
            break;
        }
    }
    diesel::sql_query("COMMIT").execute(&mut conn).unwrap();
    drop(conn);
    assert!(waiting > 0, "the pull reached the locked row");

    let error = running.await.unwrap().expect_err("the edit came first");

    assert!(
        matches!(&error, master_of_coin_backend::errors::ApiError::Conflict(m) if m.contains("edited during the pull")),
        "{error:?}"
    );
    let after = state(&fx, id).await;
    assert_eq!(after.figures(), ["-80.00", "50.00", "-80.00", "50.00"]);
}

/// A pull covers one provider's people. The others keep their shares, so the new total
/// must have room for them.
#[tokio::test]
async fn test_a_pull_leaves_room_for_the_shares_on_another_provider() {
    let fx = fixture(SplitProviderType::Splitwise);
    let (service, _, _, nikil) = with_splitpro_nikil(&fx);
    let friend = fx.person_ids[0];
    let id = fx.add_transaction_with_group("Dinner", "-90.00", DATE, None, &[friend, nikil]);
    // One more expense, so the two providers' ids for the dinner differ.
    let other = add_split(&fx, "-11.00", "5.00");
    service.sync_transaction(other).await.unwrap();
    service.sync_transaction(id).await.unwrap();
    let expense_id = record_for(&fx, id, friend, fx.provider_id)
        .and_then(|r| r.external_expense_id)
        .unwrap();
    let share_of = |person: Uuid| {
        let splits = stored_splits(&fx.pool, id);
        splits.into_iter().find(|(p, _)| *p == person).unwrap().1
    };
    let pull_with = |cost: &'static str, mine: &'static str, theirs: &'static str| {
        let mut expense = fx
            .stub
            .expenses()
            .into_iter()
            .find(|e| e.external_expense_id == expense_id)
            .unwrap();
        fx.stub.take_expense(&expense_id);
        expense.cost = cost.to_string();
        set_shares(&mut expense, &fx.payer_external_id, cost, mine);
        set_shares(&mut expense, &fx.member_external_ids[0], "0.00", theirs);
        fx.stub.seed_expense(expense);
        service.resolve_mismatch(id, &expense_id, "pull")
    };

    let error = pull_with("50.00", "20.00", "30.00").await.unwrap_err();
    assert!(error.to_string().contains("cannot exceed"), "{error}");
    assert_eq!(
        [share_of(friend), share_of(nikil)],
        [dec("30.00"), dec("30.00")]
    );

    pull_with("100.00", "60.00", "40.00").await.unwrap();
    assert_eq!(
        [share_of(friend), share_of(nikil)],
        [dec("40.00"), dec("30.00")]
    );
}

/// Import an expense of 100.00 that no transaction here is linked to, as "Missing locally"
/// in the drift report does. `shares` are `(paid, owes)` of the user and the first members.
async fn import(fx: &GroupFixture, shares: &[(&str, &str)]) -> Uuid {
    let expense_id = format!("imp345{}", &Uuid::new_v4().simple().to_string()[..10]);
    let ids = std::iter::once(&fx.payer_external_id).chain(&fx.member_external_ids);
    let users: Vec<_> = ids
        .zip(shares)
        .map(|(id, (paid, owed))| {
            json!({"external_user_id": id, "first_name": "Some", "last_name": "One",
                   "paid_share": paid, "owed_share": owed})
        })
        .collect();
    let mut expense = external_expense(&expense_id, json!(users));
    expense.cost = "100.00".to_string();
    expense.provider_type = fx.stub.provider_type();
    fx.stub.seed_expense(expense);

    let item = bulk_pull(&expense_id);
    let mut report = execute_bulk_sync(&fx.service, &fx.pool, fx.user_id, vec![item]).await;
    let item = report.items.remove(0);
    assert_eq!(item.error, None);
    item.transaction_id.expect("an imported transaction")
}

/// Divide a transaction between two uncategorised parts (#348).
async fn divide(fx: &GroupFixture, id: Uuid, amounts: [&str; 2]) {
    let parts = amounts.map(|amount| json!({"amount": amount}));
    let request = serde_json::from_value(json!({"parts": parts})).unwrap();
    transaction_service::update_transaction(&fx.pool, id, fx.user_id, request)
        .await
        .unwrap();
}

async fn part_amounts(fx: &GroupFixture, id: Uuid) -> Vec<String> {
    let transaction = transaction_service::get_transaction(&fx.pool, id, fx.user_id)
        .await
        .unwrap();
    transaction.parts.into_iter().map(|p| p.amount).collect()
}

/// A pull can't tell how a new amount divides between the categories, so it changes nothing.
/// New shares of the same amount are no problem.
#[tokio::test]
async fn test_pulling_a_new_amount_over_a_divided_transaction_is_refused() {
    for provider in BOTH {
        let fx = fixture(provider);
        let id = synced(&fx, "-100.00", "50.00").await;
        divide(&fx, id, ["-70.00", "-30.00"]).await;
        let before = state(&fx, id).await;

        set_expense(&fx, id, "120.00", [("120.00", "60.00"), ("0.00", "60.00")]);
        let error = pull(&fx, id).await.unwrap_err();
        assert!(
            error.contains("from -100.00 to -120.00") && error.contains("between categories"),
            "{error}"
        );
        assert_eq!(state(&fx, id).await.figures(), before.figures());

        set_expense(&fx, id, "100.00", [("100.00", "60.00"), ("0.00", "40.00")]);
        pull(&fx, id).await.unwrap();
        assert_eq!(
            state(&fx, id).await.figures(),
            ["-100.00", "40.00", "-100.00", "40.00"]
        );
        assert_eq!(part_amounts(&fx, id).await, ["-70.00", "-30.00"]);
    }
}

/// A sync of a bill someone else paid takes the user's share from the expense, but not when
/// that would leave the parts adding up to something else.
#[tokio::test]
async fn test_syncing_a_divided_bill_keeps_its_amount() {
    let fx = fixture(SplitProviderType::Splitwise);
    let shares = [("0.00", "31.00"), ("93.00", "62.00")];
    let id = add_debt(&fx, -30.0, 93.0, Some(&shares)).await;
    divide(&fx, id, ["-20.00", "-10.00"]).await;

    fx.service.sync_transaction(id).await.unwrap();

    assert_eq!(state(&fx, id).await.amount, dec("-30.00"));
    assert_eq!(part_amounts(&fx, id).await, ["-20.00", "-10.00"]);
}

/// An imported expense reads like the same one entered by hand: they owe the user (#345).
#[tokio::test]
async fn test_importing_an_expense_i_paid_makes_the_others_owe_me() {
    for provider in BOTH {
        let by_hand = fixture(provider);
        let id = synced(&by_hand, "-100.00", "50.00").await;
        let expected = state(&by_hand, id).await.figures();
        assert_eq!(expected, ["-100.00", "50.00", "-100.00", "50.00"]);

        let fx = fixture(provider);
        let id = import(&fx, &[("100.00", "50.00"), ("0.00", "50.00")]).await;

        assert_eq!(state(&fx, id).await.figures(), expected, "{provider}");
        assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0], "{provider}");
    }
}

#[tokio::test]
async fn test_importing_an_expense_i_paid_gives_each_person_their_own_debt() {
    for provider in BOTH {
        let fx = fixture(provider);
        let shares = [("100.00", "20.00"), ("0.00", "50.00"), ("0.00", "30.00")];
        import(&fx, &shares).await;

        for (person, owes_me) in fx.person_ids.iter().zip(["50.00", "30.00"]) {
            let balance = debt_service::balance_with(&fx.pool, *person).await.unwrap();
            let net: Vec<_> = balance.debts.iter().map(|d| dec(&d.net)).collect();
            assert_eq!(net, [dec(owes_me)], "{provider}");
        }
    }
}

/// The other direction keeps its sign: the user owes whoever paid.
#[tokio::test]
async fn test_importing_an_expense_someone_else_paid_makes_me_owe_them() {
    for provider in BOTH {
        let fx = fixture(provider);
        let id = import(&fx, &[("0.00", "50.00"), ("100.00", "50.00")]).await;

        let figures = state(&fx, id).await.figures();
        assert_eq!(figures, ["-50.00", "-50.00", "-50.00", "-50.00"]);
        assert_eq!(counts(&check(&fx).await), [1, 0, 0, 0], "{provider}");
    }
}
