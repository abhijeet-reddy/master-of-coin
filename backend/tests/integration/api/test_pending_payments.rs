//! Payments still pending at the bank (#368).
//!
//! Tests cover:
//! - the comparison rule on its own: banks whose balance counts pending payments, banks whose
//!   balance doesn't, and banks whose figures don't tell
//! - GET /api/v1/bank-providers/:id/balance: the pending list, payments the ledger already has,
//!   payments that settle, and banks that don't share them
//! - a bank sync lists pending payments, and importing one makes a normal transaction
//!
//! The bank is a stub `BankProvider`.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use super::test_bank_import_job::row;
use super::test_bank_links::Bank;
use super::v2_helpers::api_key;
use crate::common::*;
use async_trait::async_trait;
use bigdecimal::BigDecimal;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use master_of_coin_backend::{
    models::{
        ApiKeyScopes, ScopePermission,
        background_job::NewBackgroundJob,
        bank_provider::{BankComparison, ComparisonStatus},
    },
    repositories::{self, background_job::BackgroundJobRepository},
    services::{
        bank_comparison::{PendingAmount, PendingPayments, compare},
        bank_provider::{
            BankAccount, BankBalance, BankProvider, BankProviderError, BankProviders, BankTokens,
            BankTransaction, truelayer::classify_data_api_error,
        },
        bank_sync_service,
    },
    types::{BankProviderType, JobStatus, JobType},
};
use serde_json::{Value, json};
use uuid::Uuid;

fn dec(s: &str) -> BigDecimal {
    BigDecimal::from_str(s).unwrap()
}

fn balance(current: &str, available: Option<&str>, overdraft: Option<&str>) -> BankBalance {
    BankBalance {
        current: dec(current),
        available: available.map(dec),
        overdraft: overdraft.map(dec),
        currency: "USD".into(),
        updated_at: Utc::now(),
    }
}

// ============================================================================
// The rule
// ============================================================================

/// `pending` is (amount, already in the ledger).
fn compared(ledger: &str, bank: &BankBalance, pending: &[(&str, bool)]) -> BankComparison {
    let pending = pending
        .iter()
        .map(|(amount, in_ledger)| PendingAmount {
            amount: dec(amount),
            in_ledger: *in_ledger,
        })
        .collect();
    compare(&dec(ledger), bank, &PendingPayments::Amounts(pending))
}

fn is(c: &BankComparison, status: ComparisonStatus, difference: &str) {
    assert_eq!((c.status, c.difference.as_str()), (status, difference));
}

#[test]
fn test_bank_whose_balance_counts_pending_payments() {
    use ComparisonStatus::*;
    let bank = balance("960.00", Some("960.00"), None);
    is(
        &compared("1000", &bank, &[("-40.00", false)]),
        InSync,
        "0.00",
    );
    is(&compared("960", &bank, &[("-40.00", true)]), InSync, "0.00");
    is(
        &compared("985", &bank, &[("-15.00", true), ("-25.00", false)]),
        InSync,
        "0.00",
    );
    // Partly explained: only the rest is a difference.
    is(
        &compared("1012.50", &bank, &[("-40.00", false)]),
        Different,
        "-12.50",
    );
    is(
        &compared("972.50", &bank, &[("-40.00", true)]),
        Different,
        "-12.50",
    );
}

#[test]
fn test_bank_whose_balance_leaves_pending_payments_out() {
    use ComparisonStatus::*;
    let bank = balance("1000.00", Some("960.00"), None);
    is(
        &compared("1000", &bank, &[("-40.00", false)]),
        InSync,
        "0.00",
    );
    is(&compared("960", &bank, &[("-40.00", true)]), InSync, "0.00");
    is(
        &compared("1012.50", &bank, &[("-40.00", false)]),
        Different,
        "-12.50",
    );
    // The ledger lacks a settled payment of the same amount: the pending one doesn't explain it.
    is(
        &compared("1040", &bank, &[("-40.00", false)]),
        Different,
        "-40.00",
    );
}

#[test]
fn test_overdraft_is_not_taken_for_a_pending_payment() {
    use ComparisonStatus::*;
    let left_out = balance("1161.20", Some("2149.60"), Some("1000"));
    is(
        &compared("1161.20", &left_out, &[("-11.60", false)]),
        InSync,
        "0.00",
    );
    let counted = balance("1149.60", Some("2149.60"), Some("1000"));
    is(
        &compared("1161.20", &counted, &[("-11.60", false)]),
        InSync,
        "0.00",
    );
    // An overdraft the bank doesn't name: the gap could be anything.
    let unnamed = balance("1149.60", Some("2149.60"), None);
    is(
        &compared("1161.20", &unnamed, &[("-11.60", false)]),
        Uncertain,
        "-11.60",
    );
}

#[test]
fn test_nothing_is_claimed_when_the_bank_does_not_tell() {
    use ComparisonStatus::*;
    let silent = balance("960.00", None, None);
    let c = compared("1000", &silent, &[("-40.00", false)]);
    is(&c, Uncertain, "-40.00");
    assert!(c.explained_by_pending);
    let c = compared("960", &silent, &[("-40.00", false)]);
    is(&c, Uncertain, "0.00");
    assert!(c.explained_by_pending);
    let c = compared("1100", &silent, &[("-40.00", false)]);
    is(&c, Uncertain, "-140.00");
    assert!(!c.explained_by_pending);

    // Both balances leave the payment out: they look like a bank that counts it, but the ledger
    // agrees with them as they are.
    let both = balance("1000.00", Some("1000.00"), None);
    let c = compared("1000", &both, &[("-40.00", false)]);
    is(&c, Uncertain, "0.00");
    assert!(c.explained_by_pending);
}

#[test]
fn test_without_pending_payments_the_balances_are_compared_as_they_are() {
    use ComparisonStatus::*;
    let bank = balance("960.00", None, None);
    is(&compared("960", &bank, &[]), InSync, "0.00");
    is(&compared("1000", &bank, &[]), Different, "-40.00");
    // One payment out and the same amount back in: the bank's habit makes no difference.
    let cancelling = [("-40.00", false), ("40.00", false)];
    is(&compared("960", &bank, &cancelling), InSync, "0.00");

    let unknown = compare(&dec("1000"), &bank, &PendingPayments::Unavailable);
    is(&unknown, Different, "-40.00");
}

#[test]
fn test_unsupported_endpoint_is_not_an_outage() {
    let body = r#"{"error":"endpoint_not_supported","error_description":"Feature not supported by the provider"}"#;
    let e = classify_data_api_error(501, body);
    assert!(matches!(e, BankProviderError::NotSupported), "{e:?}");
    assert!(!e.is_retryable());
}

// ============================================================================
// Stub bank
// ============================================================================

#[derive(Clone)]
enum Pending {
    Payments(Vec<BankTransaction>),
    Unsupported,
    Down,
    /// The bank refuses this request only.
    Refused,
}

struct Figures {
    balance: BankBalance,
    settled: Vec<BankTransaction>,
    pending: Pending,
}

struct StubBank(Mutex<Figures>);

#[async_trait]
impl BankProvider for StubBank {
    fn provider_type(&self) -> BankProviderType {
        BankProviderType::TrueLayer
    }

    fn generate_auth_url(&self, _: &str, _: &str) -> Result<String, BankProviderError> {
        unreachable!("not used")
    }

    async fn exchange_code(&self, _: &str, _: &str) -> Result<BankTokens, BankProviderError> {
        unreachable!("not used")
    }

    async fn refresh_token(&self, _: &str) -> Result<BankTokens, BankProviderError> {
        unreachable!("not used")
    }

    async fn fetch_accounts(&self, _: &str) -> Result<Vec<BankAccount>, BankProviderError> {
        Ok(vec![])
    }

    async fn fetch_transactions(
        &self,
        _: &str,
        _: &str,
        _: DateTime<Utc>,
        _: DateTime<Utc>,
    ) -> Result<Vec<BankTransaction>, BankProviderError> {
        Ok(self.0.lock().unwrap().settled.clone())
    }

    async fn fetch_pending_transactions(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Vec<BankTransaction>, BankProviderError> {
        match self.0.lock().unwrap().pending.clone() {
            Pending::Payments(payments) => Ok(payments),
            Pending::Unsupported => Err(BankProviderError::NotSupported),
            Pending::Down => Err(BankProviderError::ProviderUnavailable),
            Pending::Refused => Err(BankProviderError::ReauthRequired),
        }
    }

    async fn fetch_balance(&self, _: &str, _: &str) -> Result<BankBalance, BankProviderError> {
        Ok(self.0.lock().unwrap().balance.clone())
    }
}

fn days_ago(days: i64) -> DateTime<Utc> {
    Utc::now() - Duration::days(days)
}

fn at(date: DateTime<Utc>) -> String {
    date.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn payment(id: &str, amount: &str, days: i64) -> BankTransaction {
    BankTransaction {
        transaction_id: id.into(),
        description: format!("CARD {id}"),
        amount: dec(amount),
        currency: "USD".into(),
        timestamp: days_ago(days),
        transaction_type: "DEBIT".into(),
        merchant_name: Some("Shop".into()),
        category: None,
    }
}

/// A connected account whose ledger holds one opening transaction of 1000.
struct Scene {
    bank: Bank,
    stub: Arc<StubBank>,
}

impl Scene {
    async fn new(label: &str, balance: BankBalance, pending: Pending) -> Self {
        let stub = Arc::new(StubBank(Mutex::new(Figures {
            balance,
            settled: vec![],
            pending,
        })));
        let provider = stub.clone();
        let server = create_test_server_with_state(|state| {
            state.bank_providers = Arc::new(BankProviders::from([(
                BankProviderType::TrueLayer,
                provider as _,
            )]));
        })
        .await;
        let bank = Bank::with_server(server, label).await;
        repositories::bank_provider::update_external_account_id(
            &get_test_db_pool(),
            bank.provider_id,
            "ext-368",
        )
        .await
        .unwrap();
        bank.add(bank.account.id, "Opening", "1000.00", &at(days_ago(60)))
            .await;
        Scene { bank, stub }
    }

    fn bank_says(&self, change: impl FnOnce(&mut Figures)) {
        change(&mut self.stub.0.lock().unwrap());
    }

    fn balance_path(&self) -> String {
        format!("/api/v1/bank-providers/{}/balance", self.bank.provider_id)
    }

    async fn balance(&self) -> Value {
        self.bank.get(&self.balance_path()).await
    }

    async fn enter(&self, title: &str, amount: &str, days: i64) -> Uuid {
        self.bank
            .add(self.bank.account.id, title, amount, &at(days_ago(days)))
            .await
    }

    /// Do what the worker does for a bank sync, and return the finished job's id.
    async fn sync(&self, from: Option<DateTime<Utc>>, to: Option<DateTime<Utc>>) -> Uuid {
        let pool = get_test_db_pool();
        let providers: HashMap<_, Arc<dyn BankProvider>> =
            HashMap::from([(BankProviderType::TrueLayer, self.stub.clone() as _)]);
        let report = bank_sync_service::sync_bank_transactions(
            &pool,
            &providers,
            self.bank.user_id,
            self.bank.provider_id,
            from,
            to,
        )
        .await
        .unwrap();
        let job = BackgroundJobRepository::create_job(
            &pool,
            NewBackgroundJob {
                user_id: self.bank.user_id,
                job_type: JobType::BankSync,
                status: JobStatus::Pending,
                previous_job_id: None,
                input: None,
            },
        )
        .unwrap();
        let result = serde_json::to_value(report).unwrap();
        BackgroundJobRepository::update_completed(&pool, job.id, result).unwrap();
        job.id
    }

    async fn report(&self, job: Uuid) -> Value {
        let path = format!("/api/v1/bank-providers/sync/{job}");
        self.bank.get(&path).await["result"].clone()
    }
}

/// (external id, pending, already imported) of every row, in order.
fn rows(report: &Value) -> Vec<(&str, bool, bool)> {
    report["transactions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["external_id"].as_str().unwrap(),
                t["pending"].as_bool().unwrap(),
                t["already_imported"].as_bool().unwrap(),
            )
        })
        .collect()
}

// ============================================================================
// Balance
// ============================================================================

#[tokio::test]
async fn test_balance_lists_pending_payments_and_is_in_sync_without_them() {
    let read_at = Utc::now() - Duration::minutes(40);
    let mut figures = balance("960.00", Some("960.00"), None);
    figures.updated_at = read_at;
    let pending = Pending::Payments(vec![payment("p1", "-15.00", 2), payment("p2", "-25.00", 1)]);
    let s = Scene::new("pend1", figures, pending).await;

    let b = s.balance().await;
    assert_eq!(b["current"], "960.00");
    assert_eq!(
        b["comparison"],
        json!({ "ledger": "1000.00", "difference": "0.00", "status": "IN_SYNC",
                "explained_by_pending": false })
    );
    assert_eq!(b["pending"]["status"], "AVAILABLE");
    assert_eq!(b["pending"]["count"], 2);
    assert_eq!(b["pending"]["total"], "-40.00");
    let listed = b["pending"]["payments"].as_array().unwrap();
    assert_eq!(listed[0]["title"], "Shop - CARD p2", "newest first");
    assert_eq!(listed[0]["amount"], "-25.00");
    assert_eq!(listed[0]["ledger_transaction"], Value::Null);
    assert_eq!(listed[1]["title"], "Shop - CARD p1");
    let told: DateTime<Utc> = b["updated_at"].as_str().unwrap().parse().unwrap();
    assert_eq!(told.timestamp(), read_at.timestamp(), "the bank's own time");

    // Reading it changes nothing.
    assert_eq!(s.bank.transactions().await.len(), 1);

    // One settles, the other is dropped by the shop: both leave the list.
    s.bank_says(|f| {
        f.balance = balance("985.00", Some("985.00"), None);
        f.pending = Pending::Payments(vec![]);
    });
    let b = s.balance().await;
    assert_eq!(b["pending"]["count"], 0);
    assert_eq!(b["pending"]["payments"], json!([]));
    assert_eq!(b["comparison"]["status"], "DIFFERENT");
    assert_eq!(b["comparison"]["difference"], "-15.00");
}

#[tokio::test]
async fn test_payment_typed_in_by_hand_is_not_counted_twice() {
    // Two coffees pending, one of them typed in.
    let pending = Pending::Payments(vec![payment("c1", "-3.50", 0), payment("c2", "-3.50", 2)]);
    let counts = balance("993.00", Some("993.00"), None);
    let s = Scene::new("pend2", counts, pending).await;
    let mine = s.enter("Coffee", "-3.50", 2).await;

    let b = s.balance().await;
    assert_eq!(b["comparison"]["ledger"], "996.50");
    assert_eq!(b["comparison"]["status"], "IN_SYNC");
    let listed = b["pending"]["payments"].as_array().unwrap();
    assert_eq!(listed[0]["ledger_transaction"], Value::Null);
    assert_eq!(
        listed[1]["ledger_transaction"],
        json!({ "id": mine, "title": "Coffee" }),
        "the closest in time"
    );

    // The same at a bank whose balance leaves pending payments out.
    s.bank_says(|f| f.balance = balance("1000.00", Some("993.00"), None));
    let b = s.balance().await;
    assert_eq!(b["comparison"]["status"], "IN_SYNC");
    assert_eq!(b["comparison"]["difference"], "0.00");
}

#[tokio::test]
async fn test_unavailable_pending_payments_do_not_break_the_balance() {
    let s = Scene::new(
        "pend3",
        balance("960.00", Some("960.00"), None),
        Pending::Unsupported,
    )
    .await;
    for (pending, status) in [
        (Pending::Unsupported, "UNSUPPORTED"),
        (Pending::Down, "FAILED"),
        (Pending::Refused, "FAILED"),
    ] {
        s.bank_says(|f| f.pending = pending);
        let b = s.balance().await;
        assert_eq!(b["current"], "960.00");
        assert_eq!(
            b["pending"],
            json!({ "status": status, "count": null, "total": null, "payments": null })
        );
        assert_eq!(b["comparison"]["status"], "DIFFERENT");
        assert_eq!(b["comparison"]["difference"], "-40.00");
    }
    // A refusal here is about this one request, so the connection stays.
    let listed = s.bank.get("/api/v1/bank-providers").await;
    assert_eq!(listed[0]["is_active"], true);
}

#[tokio::test]
async fn test_payment_in_another_currency_is_listed_but_not_added_up() {
    let mut foreign = payment("yen", "-4000.00", 1);
    foreign.currency = "JPY".into();
    let pending = Pending::Payments(vec![foreign]);
    let s = Scene::new("pend4", balance("960.00", Some("960.00"), None), pending).await;

    let b = s.balance().await;
    assert_eq!(b["pending"]["count"], 1);
    assert_eq!(b["pending"]["total"], Value::Null);
    assert_eq!(b["pending"]["payments"][0]["currency"], "JPY");
    assert_eq!(b["comparison"]["status"], "UNCERTAIN");
    assert_eq!(b["comparison"]["difference"], "-40.00");
}

#[tokio::test]
async fn test_api_key_without_transactions_gets_no_payment_list() {
    let pending = Pending::Payments(vec![payment("p1", "-40.00", 1)]);
    let s = Scene::new("pend5", balance("960.00", Some("960.00"), None), pending).await;
    let mut scopes = ApiKeyScopes {
        accounts: vec![ScopePermission::Read],
        ..Default::default()
    };
    let key = api_key(&s.bank.server, &s.bank.token, scopes.clone()).await;
    let resp = get_authenticated(&s.bank.server, &s.balance_path(), &key).await;
    assert_status(&resp, 200);
    let b: Value = extract_json(resp);
    assert_eq!(b["pending"]["total"], "-40.00");
    assert_eq!(b["pending"]["payments"], Value::Null);

    scopes.transactions = vec![ScopePermission::Read];
    let key = api_key(&s.bank.server, &s.bank.token, scopes).await;
    let b: Value = extract_json(get_authenticated(&s.bank.server, &s.balance_path(), &key).await);
    assert_eq!(b["pending"]["payments"][0]["title"], "Shop - CARD p1");
}

// ============================================================================
// Sync and import
// ============================================================================

#[tokio::test]
async fn test_pending_payment_is_imported_as_a_normal_transaction() {
    let pending = Pending::Payments(vec![payment("p1", "-40.00", 1), payment("s2", "-8.00", 1)]);
    let s = Scene::new("pend6", balance("940.00", Some("940.00"), None), pending).await;
    // s2 settled between the two requests.
    s.bank_says(|f| f.settled = vec![payment("s1", "-12.00", 3), payment("s2", "-8.00", 1)]);

    let job = s.sync(None, None).await;
    let report = s.report(job).await;
    assert_eq!(
        rows(&report),
        [
            ("p1", true, false),
            ("s1", false, false),
            ("s2", false, false)
        ]
    );
    assert_eq!(report["pending_status"], "AVAILABLE");
    assert_eq!(
        report["summary"],
        json!({ "total_fetched": 3, "already_imported": 0, "new_transactions": 2, "pending": 1 })
    );
    assert_eq!(s.bank.transactions().await.len(), 1, "only listed so far");

    let picked = vec![
        row("p1", "Trainers", "-40.00"),
        row("s1", "Lunch", "-12.00"),
    ];
    let import = s.bank.queue(job, picked, &[]).await;
    let done = s.bank.work(import).await;
    assert_eq!(done["summary"]["created"], 2);

    // Nothing sets it apart from the settled row imported beside it.
    let saved = s.bank.transactions().await;
    let find = |title: &str| saved.iter().find(|t| t["title"] == title).unwrap();
    let mut trainers = find("Trainers").clone();
    let lunch = find("Lunch");
    assert_eq!(trainers["amount"], "-40.00");
    for own in ["id", "title", "amount", "created_at", "updated_at"] {
        trainers[own] = lunch[own].clone();
    }
    assert_eq!(&trainers, lunch);

    // The bank still has it pending: it is in the ledger now, not missing from it.
    s.bank_says(|f| f.pending = Pending::Payments(vec![payment("p1", "-40.00", 1)]));
    let b = s.balance().await;
    assert_eq!(b["comparison"]["ledger"], "948.00");
    assert_eq!(b["comparison"]["difference"], "-8.00", "only s2 is missing");
    assert_eq!(
        b["pending"]["payments"][0]["ledger_transaction"]["title"],
        "Trainers"
    );
    let again = s.sync(None, None).await;
    let report = s.report(again).await;
    assert_eq!(rows(&report)[0], ("p1", true, true));
    assert_eq!(report["summary"]["pending"], 0);
}

#[tokio::test]
async fn test_sync_goes_on_without_pending_payments_and_keeps_to_its_range() {
    let s = Scene::new(
        "pend7",
        balance("960.00", None, None),
        Pending::Payments(vec![
            payment("late", "-1.00", 0),
            payment("in", "-2.00", 4),
            payment("early", "-3.00", 9),
        ]),
    )
    .await;
    let job = s.sync(Some(days_ago(6)), Some(days_ago(2))).await;
    assert_eq!(rows(&s.report(job).await), [("in", true, false)]);

    s.bank_says(|f| {
        f.settled = vec![payment("s1", "-12.00", 3)];
        f.pending = Pending::Unsupported;
    });
    let report = s.report(s.sync(None, None).await).await;
    assert_eq!(rows(&report), [("s1", false, false)]);
    assert_eq!(report["pending_status"], "UNSUPPORTED");
}

#[tokio::test]
async fn test_reports_from_before_pending_payments_still_open() {
    let b = Bank::new("pend8").await;
    let job = b.job(&[("old", "-5.00", "2026-12-10T00:00:00Z")]);
    let report = b.get(&format!("/api/v1/bank-providers/sync/{job}")).await["result"].clone();
    assert_eq!(rows(&report), [("old", false, false)]);
    assert_eq!(report["pending_status"], Value::Null);
    assert_eq!(report["summary"]["pending"], 0);
}
