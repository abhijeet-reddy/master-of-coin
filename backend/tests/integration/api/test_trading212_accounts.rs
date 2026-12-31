//! One Trading 212 account feeds one of the user's accounts (#390).
//!
//! Before, any investment account took any key, so a crypto account connected with a
//! stocks key got the stocks value, and net worth counted the stocks twice.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::common::*;
use crate::v2_helpers::*;
use async_trait::async_trait;
use axum_test::{TestResponse, TestServer};
use bigdecimal::BigDecimal;
use chrono::Utc;
use diesel::prelude::*;
use master_of_coin_backend::{
    DbPool,
    models::portfolio_sync::{AccountSyncResult, PortfolioSyncReport},
    repositories,
    schema::investment_providers,
    services::{
        investment_provider::{
            InvestmentProvider, InvestmentProviderError, InvestmentProviders, PortfolioSnapshot,
            Trading212Provider,
        },
        portfolio_sync_service::execute_portfolio_sync,
        price_service::PriceService,
        zerodha::{Kite, ZerodhaService},
    },
    types::InvestmentProviderType,
};
use serde_json::{Value, json};
use uuid::Uuid;

const STOCKS: &str = "77112233";
const ISA: &str = "77445566";
const VALUE: &str = "10000.00";

/// How the broker answers one API key.
#[derive(Clone)]
enum Answer {
    Account(&'static str),
    NoNumber,
    Revoked,
    Down,
}

/// Trading 212 with a fixed value for every account; the API key decides whose it is.
struct FakeBroker {
    answers: Mutex<HashMap<&'static str, Answer>>,
    asked: Mutex<Vec<String>>,
}

impl FakeBroker {
    fn new(answers: &[(&'static str, Answer)]) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers.iter().cloned().collect()),
            asked: Mutex::default(),
        })
    }

    fn set(&self, key: &'static str, answer: Answer) {
        self.answers.lock().unwrap().insert(key, answer);
    }

    fn take_asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

#[async_trait]
impl InvestmentProvider for FakeBroker {
    fn provider_type(&self) -> InvestmentProviderType {
        InvestmentProviderType::Trading212
    }

    async fn get_portfolio_value(
        &self,
        credentials: &Value,
    ) -> Result<PortfolioSnapshot, InvestmentProviderError> {
        let key = credentials["api_key"].as_str().unwrap();
        self.asked.lock().unwrap().push(key.to_string());
        let number = match self.answers.lock().unwrap()[key] {
            Answer::Account(number) => Some(number),
            Answer::NoNumber => None,
            Answer::Revoked => {
                return Err(InvestmentProviderError::AuthenticationFailed("401".into()));
            }
            Answer::Down => return Err(InvestmentProviderError::ApiError("503".into())),
        };
        let environment = credentials["environment"].as_str().unwrap();
        Ok(PortfolioSnapshot {
            stock_value: VALUE.parse().unwrap(),
            invested_amount: "9000.00".parse().unwrap(),
            currency: "EUR".into(),
            timestamp: Utc::now(),
            external_account_ref: number.map(|n| format!("{environment}:{n}")),
        })
    }
}

fn providers(broker: &Arc<FakeBroker>) -> InvestmentProviders {
    HashMap::from([(InvestmentProviderType::Trading212, broker.clone() as _)])
}

async fn server_with(broker: &Arc<FakeBroker>) -> TestServer {
    create_test_server_with_state(|state| {
        state.investment_providers = Arc::new(providers(broker));
    })
    .await
}

/// An investment account worth 50.00.
async fn investment(server: &TestServer, user: &TestUser, name: &str) -> Uuid {
    let response = post_authenticated(
        server,
        "/api/v1/accounts",
        user.token(),
        &json!({
            "name": name,
            "account_type": "INVESTMENT",
            "currency": "EUR",
            "initial_balance": 50.0,
        }),
    )
    .await;
    assert_status(&response, 201);
    let account: Value = extract_json(response);
    str_of(&account, "id").parse().unwrap()
}

async fn connect_in(
    server: &TestServer,
    user: &TestUser,
    account: Uuid,
    key: &str,
    environment: &str,
) -> TestResponse {
    post_authenticated(
        server,
        "/api/v1/investment-providers",
        user.token(),
        &json!({
            "account_id": account,
            "provider_type": "TRADING_212",
            "api_key": key,
            "api_secret": "secret",
            "environment": environment,
        }),
    )
    .await
}

async fn connect(server: &TestServer, user: &TestUser, account: Uuid, key: &str) -> TestResponse {
    connect_in(server, user, account, key, "live").await
}

/// Make the user's connections look like those made before the number was stored.
fn forget_numbers(user: &TestUser) {
    let mut conn = get_test_db_pool().get().unwrap();
    diesel::update(investment_providers::table)
        .filter(investment_providers::user_id.eq(user.id()))
        .set(investment_providers::external_account_ref.eq(None::<String>))
        .execute(&mut conn)
        .unwrap();
}

fn stored_number(account: Uuid) -> Option<String> {
    let mut conn = get_test_db_pool().get().unwrap();
    investment_providers::table
        .filter(investment_providers::account_id.eq(account))
        .select(investment_providers::external_account_ref)
        .first(&mut conn)
        .unwrap()
}

/// Two connections to the stocks account as they could exist before #390: `Stocks` is the
/// older one, `Crypto` the newer.
async fn shared_pair(
    server: &TestServer,
    broker: &Arc<FakeBroker>,
    user: &TestUser,
) -> (Uuid, Uuid) {
    let stocks = investment(server, user, "Stocks").await;
    let crypto = investment(server, user, "Crypto").await;
    assert_status(&connect(server, user, stocks, "key-1").await, 201);
    broker.set("key-2", Answer::Account(ISA));
    assert_status(&connect(server, user, crypto, "key-2").await, 201);
    broker.set("key-2", Answer::Account(STOCKS));
    forget_numbers(user);
    broker.take_asked();
    (stocks, crypto)
}

async fn sync(
    broker: &Arc<FakeBroker>,
    user: &TestUser,
    only: Option<Uuid>,
) -> PortfolioSyncReport {
    let input = only.map(|id| json!({ "account_id": id }));
    let pool = get_test_db_pool();
    let zerodha = unused_zerodha(&pool);
    let report = execute_portfolio_sync(&pool, &providers(broker), &zerodha, user.id(), input)
        .await
        .unwrap();
    assert!(!report.to_string().contains(STOCKS), "{report}");
    serde_json::from_value(report).unwrap()
}

/// Nothing here follows Zerodha; nobody listens at this address.
fn unused_zerodha(pool: &DbPool) -> ZerodhaService {
    let kite = Kite::at(reqwest::Client::new(), "http://127.0.0.1:1");
    let prices = PriceService::new(pool.clone(), Default::default(), None);
    ZerodhaService::new(pool.clone(), Arc::new(kite), prices)
}

fn line(report: &PortfolioSyncReport, account: Uuid) -> &AccountSyncResult {
    report
        .synced_accounts
        .iter()
        .find(|r| r.account_id == account)
        .unwrap()
}

async fn balance(account: Uuid) -> BigDecimal {
    repositories::account::calculate_balance(&get_test_db_pool(), account)
        .await
        .unwrap()
}

fn money(amount: &str) -> BigDecimal {
    amount.parse().unwrap()
}

async fn assert_refused(report: &PortfolioSyncReport, account: Uuid, reason: &str) {
    let refused = line(report, account);
    assert_eq!(refused.status, "failed");
    assert_eq!(refused.account_name, "Crypto");
    assert_eq!(refused.previous_balance, "50.00");
    assert_eq!(refused.new_value, "50.00");
    let error = refused.error.as_deref().unwrap();
    assert!(error.contains(reason), "{error}");
    assert_eq!(balance(account).await, money("50.00"));
}

const ALREADY_SYNCS: &str = "\"Stocks\" already syncs from this Trading 212 account";

#[tokio::test]
async fn test_a_second_account_on_one_trading212_account_is_refused() {
    let broker = FakeBroker::new(&[
        ("key-1", Answer::Account(STOCKS)),
        ("key-2", Answer::Account(STOCKS)),
    ]);
    let server = server_with(&broker).await;
    let user = new_user(&server, "t212same").await;
    let stocks = investment(&server, &user, "Stocks").await;
    let crypto = investment(&server, &user, "Crypto").await;

    let first = connect(&server, &user, stocks, "key-1").await;
    assert_status(&first, 201);
    assert!(!first.text().contains(STOCKS));

    let second = connect(&server, &user, crypto, "key-2").await;
    assert_status(&second, 409);
    assert!(second.text().contains("already feeds \\\"Stocks\\\""));
    assert!(!second.text().contains(STOCKS));

    // Nothing stored, and the list does not give the number away.
    let list = get_authenticated(&server, "/api/v1/investment-providers", user.token()).await;
    assert!(!list.text().contains(STOCKS));
    let list: Vec<Value> = extract_json(list);
    assert_eq!(list.len(), 1);
    assert_eq!(str_of(&list[0], "account_id"), stocks.to_string());
}

#[tokio::test]
async fn test_two_connects_at_once_store_one_trading212_account_once() {
    let broker = FakeBroker::new(&[("key-1", Answer::Account(STOCKS))]);
    let server = server_with(&broker).await;
    let user = new_user(&server, "t212race").await;
    let a = investment(&server, &user, "A").await;
    let b = investment(&server, &user, "B").await;
    let (a, b) = tokio::join!(
        connect(&server, &user, a, "key-1"),
        connect(&server, &user, b, "key-1")
    );
    let mut statuses = [a.status_code().as_u16(), b.status_code().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [201, 409]);
}

#[tokio::test]
async fn test_keys_of_different_trading212_accounts_both_connect_and_sync() {
    let broker = FakeBroker::new(&[
        ("key-1", Answer::Account(STOCKS)),
        ("key-2", Answer::Account(ISA)),
        ("key-3", Answer::Account(STOCKS)),
    ]);
    let server = server_with(&broker).await;
    let user = new_user(&server, "t212two").await;
    let stocks = investment(&server, &user, "Stocks").await;
    let isa = investment(&server, &user, "ISA").await;
    let practice = investment(&server, &user, "Practice").await;
    assert_status(&connect(&server, &user, stocks, "key-1").await, 201);
    assert_status(&connect(&server, &user, isa, "key-2").await, 201);
    // The same number in the other environment is another account.
    assert_status(
        &connect_in(&server, &user, practice, "key-3", "demo").await,
        201,
    );

    let report = sync(&broker, &user, None).await;
    assert_eq!((report.total_synced, report.total_failed), (3, 0));
    assert_eq!(balance(isa).await, money(VALUE));
}

#[tokio::test]
async fn test_another_user_can_connect_the_same_trading212_account() {
    let broker = FakeBroker::new(&[("key-1", Answer::Account(STOCKS))]);
    let server = server_with(&broker).await;
    let first = new_user(&server, "t212first").await;
    let second = new_user(&server, "t212second").await;
    let theirs = investment(&server, &first, "Private name").await;
    let own = investment(&server, &second, "Own").await;
    assert_status(&connect(&server, &first, theirs, "key-1").await, 201);

    let response = connect(&server, &second, own, "key-1").await;
    assert_status(&response, 201);
    assert!(!response.text().contains("Private name"));

    let report = sync(&broker, &second, None).await;
    assert_eq!(line(&report, own).status, "synced");
    assert_eq!(report.synced_accounts.len(), 1);
}

#[tokio::test]
async fn test_a_freed_trading212_account_can_be_connected_again() {
    let broker = FakeBroker::new(&[("key-1", Answer::Account(STOCKS))]);
    let server = server_with(&broker).await;
    let user = new_user(&server, "t212free").await;
    let old = investment(&server, &user, "Old").await;
    let new = investment(&server, &user, "New").await;
    let provider: Value = extract_json(connect(&server, &user, old, "key-1").await);
    assert_status(&connect(&server, &user, new, "key-1").await, 409);

    let path = format!("/api/v1/investment-providers/{}", str_of(&provider, "id"));
    assert_status(
        &delete_authenticated(&server, &path, user.token()).await,
        204,
    );
    assert_status(&connect(&server, &user, new, "key-1").await, 201);
}

#[tokio::test]
async fn test_of_two_existing_connections_only_the_older_syncs() {
    let broker = FakeBroker::new(&[("key-1", Answer::Account(STOCKS))]);
    let server = server_with(&broker).await;
    let user = new_user(&server, "t212pair").await;
    let (stocks, crypto) = shared_pair(&server, &broker, &user).await;

    let report = sync(&broker, &user, None).await;
    assert_eq!((report.total_synced, report.total_failed), (1, 1));
    assert_eq!(line(&report, stocks).status, "synced");
    assert_eq!(balance(stocks).await, money(VALUE));
    assert_refused(&report, crypto, ALREADY_SYNCS).await;
    assert_eq!(stored_number(stocks), stored_number(crypto));
    assert_eq!(broker.take_asked(), ["key-1", "key-2"]);

    // From now on the newer one is refused without spending a request.
    let report = sync(&broker, &user, None).await;
    assert_eq!(line(&report, stocks).status, "no_change");
    assert_refused(&report, crypto, ALREADY_SYNCS).await;
    assert_eq!(broker.take_asked(), ["key-1"]);
}

/// The sync button of one account runs without the other, so the older connection may
/// never have been identified.
#[tokio::test]
async fn test_syncing_only_the_newer_connection_is_refused_too() {
    let broker = FakeBroker::new(&[("key-1", Answer::Account(STOCKS))]);
    let server = server_with(&broker).await;
    let user = new_user(&server, "t212newer").await;
    let (stocks, crypto) = shared_pair(&server, &broker, &user).await;

    let report = sync(&broker, &user, Some(crypto)).await;
    assert_refused(&report, crypto, ALREADY_SYNCS).await;
    assert_eq!(balance(stocks).await, money("50.00"));
}

#[tokio::test]
async fn test_an_older_connection_that_cannot_be_checked_changes_nothing() {
    let broker = FakeBroker::new(&[("key-1", Answer::Account(STOCKS))]);
    let server = server_with(&broker).await;
    let user = new_user(&server, "t212down").await;
    let (_, crypto) = shared_pair(&server, &broker, &user).await;

    broker.set("key-1", Answer::Down);
    let report = sync(&broker, &user, Some(crypto)).await;
    assert_refused(&report, crypto, "Couldn't check whether \"Stocks\"").await;

    // A revoked key can never answer, so it must not block the other account for good.
    broker.set("key-1", Answer::Revoked);
    let report = sync(&broker, &user, Some(crypto)).await;
    assert_eq!(line(&report, crypto).status, "synced");
}

/// Archived accounts never sync, so they do not hold on to the Trading 212 account.
#[tokio::test]
async fn test_an_archived_account_does_not_block_the_newer_one() {
    let broker = FakeBroker::new(&[("key-1", Answer::Account(STOCKS))]);
    let server = server_with(&broker).await;
    let user = new_user(&server, "t212arch").await;
    let (stocks, crypto) = shared_pair(&server, &broker, &user).await;
    let path = format!("/api/v1/accounts/{stocks}/archive");
    let archived = post_authenticated(&server, &path, user.token(), &json!({})).await;
    assert_status(&archived, 200);

    let report = sync(&broker, &user, None).await;
    assert_eq!(report.synced_accounts.len(), 1);
    assert_eq!(line(&report, crypto).status, "synced");
}

#[tokio::test]
async fn test_a_single_connection_syncs_as_before() {
    let broker = FakeBroker::new(&[("key-1", Answer::Account(STOCKS))]);
    let server = server_with(&broker).await;
    let user = new_user(&server, "t212one").await;
    let stocks = investment(&server, &user, "Stocks").await;
    assert_status(&connect(&server, &user, stocks, "key-1").await, 201);
    forget_numbers(&user);
    broker.take_asked();

    let report = sync(&broker, &user, Some(stocks)).await;
    let synced = line(&report, stocks);
    assert_eq!(synced.status, "synced");
    assert_eq!(synced.previous_balance, "50.00");
    assert_eq!(synced.new_value, VALUE);
    assert_eq!(synced.adjustment_amount, "9950.00");
    assert!(synced.adjustment_transaction_id.is_some());
    assert_eq!(balance(stocks).await, money(VALUE));
    assert_eq!(broker.take_asked(), ["key-1"]);

    // A reply without the number still syncs.
    forget_numbers(&user);
    broker.set("key-1", Answer::NoNumber);
    let report = sync(&broker, &user, Some(stocks)).await;
    assert_eq!(line(&report, stocks).status, "no_change");
}

#[test]
fn test_the_account_number_is_read_with_its_environment() {
    let body = json!({
        "id": 77112233,
        "currency": "EUR",
        "totalValue": 99999.0,
        "cash": { "availableToTrade": 5.0, "reservedForOrders": 0.0, "inPies": 0.5 },
        "investments": { "currentValue": 9999.5, "totalCost": 9000.0 },
    });
    let read = |body: &Value, environment| {
        Trading212Provider::snapshot_from_summary(&body.to_string(), environment).unwrap()
    };
    let live = read(&body, "live");
    assert_eq!(live.external_account_ref.as_deref(), Some("live:77112233"));
    assert_eq!(live.stock_value, money(VALUE));
    assert_eq!(live.invested_amount, money("9000.00"));
    assert_eq!(
        read(&body, "demo").external_account_ref.as_deref(),
        Some("demo:77112233")
    );

    let mut without = body.clone();
    without.as_object_mut().unwrap().remove("id");
    assert_eq!(read(&without, "live").external_account_ref, None);
}
