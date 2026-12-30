//! Pulling an expense the user paid: it lands in their default account for the expense's
//! currency (#42).

use super::*;
use diesel::PgConnection;
use master_of_coin_backend::models::user_preferences::UpdateUserPreferencesRequest;
use master_of_coin_backend::schema::accounts;
use master_of_coin_backend::services::preferences_service;

/// A second EUR account, newer than the fixture's. Without a default the newest one wins.
fn newer_account(fx: &GroupFixture, conn: &mut PgConnection) -> Uuid {
    AccountFactory::new(fx.user_id)
        .name("Newer Account")
        .currency(CurrencyCode::Eur)
        .build(conn)
        .id
}

async fn set_default(fx: &GroupFixture, currency: CurrencyCode, account_id: Uuid) {
    preferences_service::update_preferences(
        &fx.pool,
        fx.user_id,
        UpdateUserPreferencesRequest {
            default_accounts: Some(HashMap::from([(currency, account_id)])),
            ..Default::default()
        },
    )
    .await
    .expect("the default account is saved");
}

/// Pull an expense and return the account it was booked in.
async fn pull(fx: &GroupFixture, paid_by_me: bool) -> Uuid {
    let id = format!("def42{}", &Uuid::new_v4().simple().to_string()[..10]);
    let (mine, theirs) = if paid_by_me {
        ("30.00", "0.00")
    } else {
        ("0.00", "30.00")
    };
    let expense = external_expense(
        &id,
        json!([
            {"external_user_id": "900001", "first_name": "Group", "last_name": "Payer",
             "paid_share": mine, "owed_share": "15.00"},
            {"external_user_id": "990042", "first_name": "Other", "last_name": "Person",
             "paid_share": theirs, "owed_share": "15.00"},
        ]),
    );
    let result = fx
        .service
        .sync_external_expense(fx.user_id, &expense, fx.provider_id)
        .await
        .expect("the pull succeeds");
    assert_eq!(result["status"], "imported", "{}", result);
    let tx: Uuid = result["transaction_id"].as_str().unwrap().parse().unwrap();
    transactions::table
        .find(tx)
        .select(transactions::account_id)
        .first(&mut fx.pool.get().unwrap())
        .unwrap()
}

fn eur_fixture() -> GroupFixture {
    setup_group_fixture(GroupFixtureOptions {
        currency: CurrencyCode::Eur,
        ..Default::default()
    })
}

#[tokio::test]
async fn test_pull_uses_the_default_account_of_the_currency() {
    let fx = eur_fixture();
    let newer = newer_account(&fx, &mut fx.pool.get().unwrap());
    assert_eq!(pull(&fx, true).await, newer, "no default: the old rule");

    set_default(&fx, CurrencyCode::Eur, fx.account_id).await;
    assert_eq!(pull(&fx, true).await, fx.account_id);
}

#[tokio::test]
async fn test_pull_ignores_a_default_of_another_currency() {
    let fx = eur_fixture();
    let mut conn = fx.pool.get().unwrap();
    let newer = newer_account(&fx, &mut conn);
    let pounds = AccountFactory::new(fx.user_id)
        .currency(CurrencyCode::Gbp)
        .build(&mut conn)
        .id;
    drop(conn);

    set_default(&fx, CurrencyCode::Gbp, pounds).await;
    assert_eq!(pull(&fx, true).await, newer);
}

#[tokio::test]
async fn test_pull_ignores_an_archived_default_account() {
    let fx = eur_fixture();
    let newer = newer_account(&fx, &mut fx.pool.get().unwrap());
    set_default(&fx, CurrencyCode::Eur, fx.account_id).await;

    diesel::update(accounts::table.find(fx.account_id))
        .set(accounts::archived_at.eq(Some(Utc::now())))
        .execute(&mut fx.pool.get().unwrap())
        .unwrap();
    assert_eq!(pull(&fx, true).await, newer);
}

#[tokio::test]
async fn test_pull_of_an_expense_someone_else_paid_stays_in_the_debt_account() {
    let fx = eur_fixture();
    set_default(&fx, CurrencyCode::Eur, fx.account_id).await;
    assert_ne!(pull(&fx, false).await, fx.account_id);
}
