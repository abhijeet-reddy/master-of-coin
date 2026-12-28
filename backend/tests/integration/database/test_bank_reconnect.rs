//! Bank sync dedupe survives a reconnect (#141).
//!
//! Tests cover:
//! - import → disconnect → reconnect (same account) → sync: rows stay
//!   `already_imported` and the connection id is unchanged
//! - disconnect keeps the row, wipes credentials, sets `disconnected_at`
//! - consent expiry → reconnect keeps history, row active, `disconnected_at` NULL
//! - reconnect clears `external_account_id`; sync is refused until relinked
//! - a refresh or deactivate carrying a stale `credentials_version` writes nothing
//!   (a reconnect during the sync keeps its new tokens and stays active)
//! - importing from an older job, and two imports at once, create no duplicates
//!   and keep the original link
//! - re-importing a soft-deleted transaction moves the link
//! - a failing sync-record write rolls back its transaction (both import paths)
//! - restoring from trash after a re-import (#58): refused while the newer copy
//!   is live, takes the link back once that copy is deleted too
//!
//! The bank is a mock `BankProvider`; some mocks reconnect or disconnect the
//! connection from inside a provider call to reproduce a race with the user.

use super::common;
use async_trait::async_trait;
use bigdecimal::BigDecimal;
use chrono::{DateTime, Duration, Utc};
use diesel::prelude::*;
use master_of_coin_backend::{
    DbPool,
    errors::ApiError,
    models::{
        BankLinkRequest, BankProviderRecord, BankSyncMetadata, CreateTransactionRequest,
        NewAccount, bank_sync::BankSyncReport,
    },
    repositories,
    schema::{bank_sync_records, transactions},
    services::{
        bank_provider::{
            BankAccount, BankBalance, BankProvider, BankProviderError, BankTokens, BankTransaction,
        },
        bank_sync_service, transaction_service,
    },
    types::{AccountType, BankProviderType, CurrencyCode},
    utils::encryption,
};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

const EXT_ACCOUNT: &str = "ext-acc-1";

// ============================================================================
// Mock bank
// ============================================================================

/// What the mock does to the connection while a provider call is in flight.
#[derive(Clone, Copy, PartialEq)]
enum Race {
    None,
    /// Refresh: the user reconnects first, then the refresh returns new tokens.
    ReconnectThenRefreshOk,
    /// Refresh: the user reconnects first, then the refresh says consent expired.
    ReconnectThenRefreshExpired,
    /// Refresh: consent expired, no race.
    RefreshExpired,
    /// Fetch: the user disconnects while transactions are being fetched.
    DisconnectDuringFetch,
}

struct MockBank {
    pool: DbPool,
    user_id: Uuid,
    account_id: Uuid,
    txns: Vec<BankTransaction>,
    race: Race,
}

#[async_trait]
impl BankProvider for MockBank {
    fn provider_type(&self) -> BankProviderType {
        BankProviderType::TrueLayer
    }

    fn generate_auth_url(&self, _: &str, _: &str) -> Result<String, BankProviderError> {
        Ok("https://example.invalid/auth".into())
    }

    async fn exchange_code(&self, _: &str, _: &str) -> Result<BankTokens, BankProviderError> {
        unreachable!("not used")
    }

    async fn refresh_token(&self, _: &str) -> Result<BankTokens, BankProviderError> {
        if matches!(
            self.race,
            Race::ReconnectThenRefreshOk | Race::ReconnectThenRefreshExpired
        ) {
            bank_sync_service::store_connection(
                &self.pool,
                self.user_id,
                self.account_id,
                creds("reconnected-token", Utc::now() + Duration::hours(1)),
            )
            .await
            .unwrap();
        }
        match self.race {
            Race::ReconnectThenRefreshOk | Race::None => Ok(BankTokens {
                access_token: "refreshed-token".into(),
                refresh_token: Some("refresh-2".into()),
                expires_at: Some(Utc::now() + Duration::hours(1)),
            }),
            _ => Err(BankProviderError::TokenExpired),
        }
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
        if self.race == Race::DisconnectDuringFetch {
            let p = repositories::bank_provider::find_by_account_id(&self.pool, self.account_id)
                .await
                .unwrap()
                .unwrap();
            repositories::bank_provider::disconnect(&self.pool, p.id)
                .await
                .unwrap();
        }
        Ok(self.txns.clone())
    }

    async fn fetch_balance(&self, _: &str, _: &str) -> Result<BankBalance, BankProviderError> {
        Err(BankProviderError::ApiError("no balance in tests".into()))
    }
}

// ============================================================================
// Helpers
// ============================================================================

struct Fixture {
    pool: DbPool,
    _guard: common::UserCleanup,
    user_id: Uuid,
    account_id: Uuid,
    provider_id: Uuid,
}

fn creds(access: &str, expires_at: DateTime<Utc>) -> serde_json::Value {
    let json = serde_json::json!({
        "access_token": access,
        "refresh_token": "refresh-1",
        "token_expires_at": expires_at.to_rfc3339(),
    });
    serde_json::Value::String(encryption::encrypt_credentials(&json).unwrap())
}

fn access_token(record: &BankProviderRecord) -> String {
    let creds = encryption::decrypt_credentials(record.credentials.as_str().unwrap()).unwrap();
    creds["access_token"].as_str().unwrap().to_string()
}

fn bank_txn(id: &str, amount: &str) -> BankTransaction {
    BankTransaction {
        transaction_id: id.to_string(),
        description: format!("Shop {id}"),
        amount: BigDecimal::from_str(amount).unwrap(),
        currency: "EUR".into(),
        timestamp: Utc::now() - Duration::days(2),
        transaction_type: "DEBIT".into(),
        merchant_name: None,
        category: None,
    }
}

fn three_txns() -> Vec<BankTransaction> {
    vec![
        bank_txn("tl-txn-1", "-10.50"),
        bank_txn("tl-txn-2", "-20.25"),
        bank_txn("tl-txn-3", "-30.75"),
    ]
}

/// User, CHECKING account and a connected, linked bank connection.
async fn fixture(label: &str, token_expires_at: DateTime<Utc>) -> Fixture {
    let pool = common::get_test_db_pool();
    let user = {
        let mut conn = pool.get().unwrap();
        common::create_test_user(&mut conn, label).unwrap()
    };
    let guard = common::UserCleanup {
        pool: pool.clone(),
        user_id: user.id,
    };
    let account = repositories::account::create_account(
        &pool,
        user.id,
        NewAccount {
            user_id: user.id,
            name: "Current".into(),
            account_type: AccountType::Checking,
            currency: CurrencyCode::Eur,
            notes: None,
        },
    )
    .await
    .unwrap();
    let provider = bank_sync_service::store_connection(
        &pool,
        user.id,
        account.id,
        creds("token-1", token_expires_at),
    )
    .await
    .unwrap();
    repositories::bank_provider::update_external_account_id(&pool, provider.id, EXT_ACCOUNT)
        .await
        .unwrap();
    Fixture {
        pool,
        _guard: guard,
        user_id: user.id,
        account_id: account.id,
        provider_id: provider.id,
    }
}

fn bank(
    f: &Fixture,
    txns: Vec<BankTransaction>,
    race: Race,
) -> HashMap<BankProviderType, Arc<dyn BankProvider>> {
    let mut map: HashMap<BankProviderType, Arc<dyn BankProvider>> = HashMap::new();
    map.insert(
        BankProviderType::TrueLayer,
        Arc::new(MockBank {
            pool: f.pool.clone(),
            user_id: f.user_id,
            account_id: f.account_id,
            txns,
            race,
        }),
    );
    map
}

async fn sync(
    f: &Fixture,
    txns: Vec<BankTransaction>,
    race: Race,
) -> Result<BankSyncReport, ApiError> {
    bank_sync_service::sync_bank_transactions(
        &f.pool,
        &bank(f, txns, race),
        f.user_id,
        f.provider_id,
        None,
        None,
    )
    .await
}

async fn import_all(
    f: &Fixture,
    report: &BankSyncReport,
) -> master_of_coin_backend::models::bank_sync::BankImportResult {
    let ids: Vec<String> = report
        .transactions
        .iter()
        .map(|t| t.external_id.clone())
        .collect();
    bank_sync_service::import_transactions(
        &f.pool,
        f.user_id,
        f.provider_id,
        f.account_id,
        report,
        &ids,
    )
    .await
    .unwrap()
}

async fn provider(f: &Fixture) -> BankProviderRecord {
    repositories::bank_provider::find_by_id(&f.pool, f.provider_id)
        .await
        .unwrap()
        .expect("the connection row must still exist")
}

/// Live (not soft-deleted) transactions in the fixture account.
fn live_txn_ids(f: &Fixture) -> Vec<Uuid> {
    let mut conn = f.pool.get().unwrap();
    transactions::table
        .filter(transactions::account_id.eq(f.account_id))
        .filter(transactions::deleted_at.is_null())
        .select(transactions::id)
        .load(&mut conn)
        .unwrap()
}

/// external id → linked transaction id, for the fixture connection.
fn links(f: &Fixture) -> HashMap<String, Option<Uuid>> {
    let mut conn = f.pool.get().unwrap();
    bank_sync_records::table
        .filter(bank_sync_records::bank_provider_id.eq(f.provider_id))
        .select((
            bank_sync_records::external_transaction_id,
            bank_sync_records::transaction_id,
        ))
        .load::<(String, Option<Uuid>)>(&mut conn)
        .unwrap()
        .into_iter()
        .collect()
}

fn later() -> DateTime<Utc> {
    Utc::now() + Duration::hours(1)
}

fn expired() -> DateTime<Utc> {
    Utc::now() - Duration::hours(1)
}

fn changed_msg(e: &ApiError) -> bool {
    bank_sync_service::job_error_message(e)
        == "Bank sync failed: The bank connection changed while syncing. Please run the sync again."
}

// ============================================================================
// Disconnect / reconnect keeps the history
// ============================================================================

#[tokio::test]
async fn import_disconnect_reconnect_sync_keeps_already_imported() {
    let f = fixture("bank141a", later()).await;

    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    assert_eq!(report.summary.new_transactions, 3);
    assert_eq!(import_all(&f, &report).await.imported_count, 3);

    // Disconnect: row kept, credentials wiped, inactive, disconnected_at set.
    let before = provider(&f).await;
    let disconnected = repositories::bank_provider::disconnect(&f.pool, f.provider_id)
        .await
        .unwrap();
    assert_eq!(disconnected.id, f.provider_id);
    assert!(!disconnected.is_active);
    assert!(disconnected.disconnected_at.is_some());
    assert!(
        disconnected.credentials.is_null(),
        "credentials must be wiped"
    );
    assert_eq!(
        disconnected.credentials_version,
        before.credentials_version + 1
    );
    assert_eq!(links(&f).len(), 3, "import history survives a disconnect");

    // A disconnected connection does not sync.
    assert!(sync(&f, three_txns(), Race::None).await.is_err());

    // Reconnect the same account: same row, active, relink required.
    let reconnected = bank_sync_service::store_connection(
        &f.pool,
        f.user_id,
        f.account_id,
        creds("token-2", later()),
    )
    .await
    .unwrap();
    assert_eq!(
        reconnected.id, f.provider_id,
        "bank_provider_id must not change"
    );
    assert!(reconnected.is_active);
    assert!(reconnected.disconnected_at.is_none());
    assert!(reconnected.external_account_id.is_none());
    assert_eq!(access_token(&reconnected), "token-2");
    assert_eq!(
        reconnected.credentials_version,
        disconnected.credentials_version + 1
    );

    // Sync is refused until a bank account is linked again.
    let err = sync(&f, three_txns(), Race::None).await.unwrap_err();
    assert!(
        bank_sync_service::job_error_message(&err).contains("link a bank account"),
        "{err:?}"
    );

    repositories::bank_provider::update_external_account_id(&f.pool, f.provider_id, EXT_ACCOUNT)
        .await
        .unwrap();
    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    assert_eq!(report.bank_provider_id, f.provider_id.to_string());
    assert_eq!(report.summary.already_imported, 3);
    assert_eq!(report.summary.new_transactions, 0);
    assert!(report.transactions.iter().all(|t| t.already_imported));
}

#[tokio::test]
async fn reconnect_without_disconnect_keeps_the_row() {
    let f = fixture("bank141b", later()).await;
    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    import_all(&f, &report).await;

    let again = bank_sync_service::store_connection(
        &f.pool,
        f.user_id,
        f.account_id,
        creds("token-2", later()),
    )
    .await
    .unwrap();
    assert_eq!(again.id, f.provider_id);
    assert_eq!(links(&f).len(), 3);
}

#[tokio::test]
async fn consent_expiry_then_reconnect_keeps_history() {
    let f = fixture("bank141c", later()).await;
    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    import_all(&f, &report).await;

    // Token expired and the refresh says consent expired → deactivated, not disconnected.
    repositories::bank_provider::reconnect(&f.pool, f.provider_id, creds("token-1", expired()))
        .await
        .unwrap();
    repositories::bank_provider::update_external_account_id(&f.pool, f.provider_id, EXT_ACCOUNT)
        .await
        .unwrap();
    let err = sync(&f, three_txns(), Race::RefreshExpired)
        .await
        .unwrap_err();
    assert!(
        bank_sync_service::job_error_message(&err).contains("confirm access again"),
        "{err:?}"
    );
    let expired_row = provider(&f).await;
    assert!(!expired_row.is_active);
    assert!(
        expired_row.disconnected_at.is_none(),
        "expiry is not a disconnect"
    );
    assert!(!expired_row.credentials.is_null());
    assert_eq!(links(&f).len(), 3);

    let reconnected = bank_sync_service::store_connection(
        &f.pool,
        f.user_id,
        f.account_id,
        creds("token-2", later()),
    )
    .await
    .unwrap();
    assert_eq!(reconnected.id, f.provider_id);
    assert!(reconnected.is_active);
    assert!(reconnected.disconnected_at.is_none());
    assert_eq!(links(&f).len(), 3);
}

// ============================================================================
// Version lock
// ============================================================================

#[tokio::test]
async fn stale_refresh_does_not_overwrite_a_reconnect() {
    let f = fixture("bank141d", expired()).await;

    let err = sync(&f, three_txns(), Race::ReconnectThenRefreshOk)
        .await
        .unwrap_err();
    assert!(changed_msg(&err), "{err:?}");

    let row = provider(&f).await;
    assert!(row.is_active);
    assert_eq!(
        access_token(&row),
        "reconnected-token",
        "reconnect tokens kept"
    );
    assert_eq!(row.credentials_version, 2, "only the reconnect bumped it");
    assert!(row.last_sync_at.is_none(), "the aborted job wrote nothing");
}

#[tokio::test]
async fn stale_deactivate_keeps_a_reconnect_active() {
    let f = fixture("bank141e", expired()).await;

    let err = sync(&f, three_txns(), Race::ReconnectThenRefreshExpired)
        .await
        .unwrap_err();
    assert!(changed_msg(&err), "{err:?}");

    let row = provider(&f).await;
    assert!(
        row.is_active,
        "a stale deactivate must not switch off the reconnect"
    );
    assert_eq!(access_token(&row), "reconnected-token");
}

#[tokio::test]
async fn disconnect_during_fetch_aborts_the_job() {
    let f = fixture("bank141f", later()).await;

    let err = sync(&f, three_txns(), Race::DisconnectDuringFetch)
        .await
        .unwrap_err();
    assert!(changed_msg(&err), "{err:?}");

    let row = provider(&f).await;
    assert!(!row.is_active);
    assert!(row.disconnected_at.is_some());
    assert!(row.last_sync_at.is_none());
}

#[tokio::test]
async fn refresh_with_current_version_bumps_it() {
    let f = fixture("bank141g", expired()).await;
    sync(&f, three_txns(), Race::None).await.unwrap();
    let row = provider(&f).await;
    assert_eq!(access_token(&row), "refreshed-token");
    assert_eq!(row.credentials_version, 2);
    assert!(row.last_sync_at.is_some());
}

// ============================================================================
// Imports cannot create duplicates
// ============================================================================

#[tokio::test]
async fn import_from_an_older_job_creates_no_duplicates() {
    let f = fixture("bank141h", later()).await;
    let old_report = sync(&f, three_txns(), Race::None).await.unwrap();

    assert_eq!(import_all(&f, &old_report).await.imported_count, 3);
    let original = links(&f);

    // The saved report still says "not imported" for every row.
    assert!(old_report.transactions.iter().all(|t| !t.already_imported));
    let again = import_all(&f, &old_report).await;
    assert_eq!(again.imported_count, 0);
    assert_eq!(again.skipped_count, 3);
    assert_eq!(live_txn_ids(&f).len(), 3);
    assert_eq!(links(&f), original, "the original links stay in place");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_imports_at_once_create_no_duplicates() {
    let f = fixture("bank141i", later()).await;
    let report = sync(&f, three_txns(), Race::None).await.unwrap();

    let (a, b) = tokio::join!(import_all(&f, &report), import_all(&f, &report));
    assert_eq!(a.imported_count + b.imported_count, 3);
    assert_eq!(a.skipped_count + b.skipped_count, 3);
    assert_eq!(live_txn_ids(&f).len(), 3);

    let linked: Vec<Uuid> = links(&f).into_values().flatten().collect();
    let mut live = live_txn_ids(&f);
    live.sort();
    let mut linked_sorted = linked.clone();
    linked_sorted.sort();
    assert_eq!(linked_sorted, live, "every live transaction is linked");
}

#[tokio::test]
async fn reimporting_a_soft_deleted_transaction_moves_the_link() {
    let f = fixture("bank141j", later()).await;
    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    import_all(&f, &report).await;

    let old_id = links(&f)["tl-txn-2"].unwrap();
    {
        let mut conn = f.pool.get().unwrap();
        diesel::update(transactions::table.find(old_id))
            .set(transactions::deleted_at.eq(Some(Utc::now())))
            .execute(&mut conn)
            .unwrap();
    }

    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    assert_eq!(report.summary.new_transactions, 1);
    let result = import_all(&f, &report).await;
    assert_eq!(result.imported_count, 1);
    assert_eq!(result.skipped_count, 2);

    let new_id = links(&f)["tl-txn-2"].unwrap();
    assert_ne!(new_id, old_id);
    assert!(live_txn_ids(&f).contains(&new_id));
    assert_eq!(live_txn_ids(&f).len(), 3);
}

// ============================================================================
// Restoring from trash after a re-import (#58)
// ============================================================================

async fn trash(f: &Fixture, id: Uuid) {
    transaction_service::delete_transaction(&f.pool, id, f.user_id)
        .await
        .unwrap();
}

async fn restore(f: &Fixture, id: Uuid) -> Result<(), ApiError> {
    transaction_service::restore_transaction(&f.pool, id, f.user_id)
        .await
        .map(|_| ())
}

fn is_deleted(f: &Fixture, id: Uuid) -> bool {
    let mut conn = f.pool.get().unwrap();
    transactions::table
        .find(id)
        .select(transactions::deleted_at)
        .first::<Option<DateTime<Utc>>>(&mut conn)
        .unwrap()
        .is_some()
}

/// Import three rows, trash tl-txn-2 and import it again.
/// Returns (original id, re-imported id).
async fn trash_and_reimport(f: &Fixture) -> (Uuid, Uuid) {
    let report = sync(f, three_txns(), Race::None).await.unwrap();
    import_all(f, &report).await;
    let original = links(f)["tl-txn-2"].unwrap();
    trash(f, original).await;

    let report = sync(f, three_txns(), Race::None).await.unwrap();
    assert_eq!(import_all(f, &report).await.imported_count, 1);
    let copy = links(f)["tl-txn-2"].unwrap();
    assert_ne!(copy, original);
    (original, copy)
}

#[tokio::test]
async fn restoring_the_original_while_its_reimport_is_live_is_refused() {
    let f = fixture("bank58a", later()).await;
    let (original, copy) = trash_and_reimport(&f).await;

    let err = restore(&f, original).await.unwrap_err();
    assert!(matches!(err, ApiError::Conflict(_)), "{err:?}");
    assert!(
        err.to_string().contains("imported again"),
        "the refusal says why: {err}"
    );

    assert!(is_deleted(&f, original), "the original stays in trash");
    assert_eq!(live_txn_ids(&f).len(), 3, "no second live copy");
    assert_eq!(links(&f)["tl-txn-2"], Some(copy), "the link stays put");
}

#[tokio::test]
async fn restoring_the_original_after_its_reimport_was_trashed_takes_the_link_back() {
    let f = fixture("bank58b", later()).await;
    let (original, copy) = trash_and_reimport(&f).await;
    trash(&f, copy).await;

    restore(&f, original).await.unwrap();
    assert!(!is_deleted(&f, original));
    assert_eq!(links(&f)["tl-txn-2"], Some(original), "the link comes back");

    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    assert_eq!(
        report.summary.already_imported, 3,
        "the restored row counts as imported"
    );
    assert_eq!(report.summary.new_transactions, 0);

    // The trashed copy is now the superseded one: restoring it is refused.
    let err = restore(&f, copy).await.unwrap_err();
    assert!(matches!(err, ApiError::Conflict(_)), "{err:?}");
    assert!(is_deleted(&f, copy));
    assert_eq!(live_txn_ids(&f).len(), 3);
}

#[tokio::test]
async fn restoring_without_a_reimport_keeps_the_link() {
    let f = fixture("bank58c", later()).await;
    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    import_all(&f, &report).await;
    let original = links(&f)["tl-txn-1"].unwrap();

    trash(&f, original).await;
    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    assert_eq!(
        report.summary.new_transactions, 1,
        "a trashed row shows as new"
    );

    restore(&f, original).await.unwrap();
    assert_eq!(links(&f)["tl-txn-1"], Some(original));
    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    assert_eq!(report.summary.already_imported, 3);
}

#[tokio::test]
async fn deleting_the_superseded_original_forever_keeps_the_reimport_linked() {
    let f = fixture("bank58d", later()).await;
    let (original, copy) = trash_and_reimport(&f).await;

    transaction_service::permanent_delete_transaction(&f.pool, original, f.user_id)
        .await
        .unwrap();
    assert_eq!(links(&f)["tl-txn-2"], Some(copy));
    assert_eq!(live_txn_ids(&f).len(), 3);
}

#[tokio::test]
async fn failing_record_write_rolls_back_its_transaction() {
    let f = fixture("bank141k", later()).await;
    // external_transaction_id is VARCHAR(255): a longer id fails the record write
    // after the transaction row was inserted.
    let too_long = "x".repeat(300);
    let report = sync(
        &f,
        vec![bank_txn("tl-ok", "-5.00"), bank_txn(&too_long, "-6.00")],
        Race::None,
    )
    .await
    .unwrap();

    let result = import_all(&f, &report).await;
    assert_eq!(result.imported_count, 1);
    assert_eq!(result.errors.len(), 1, "{:?}", result.errors);
    assert_eq!(
        live_txn_ids(&f).len(),
        1,
        "no unlinked transaction is left behind"
    );
    assert_eq!(links(&f).len(), 1);
}

// ============================================================================
// Bulk create with bank_sync_metadata (the transactions import page)
// ============================================================================

fn create_req(f: &Fixture, title: &str, amount: &str) -> CreateTransactionRequest {
    serde_json::from_value(serde_json::json!({
        "account_id": f.account_id,
        "title": title,
        "amount": amount,
        "date": (Utc::now() - Duration::days(1)).to_rfc3339(),
    }))
    .unwrap()
}

async fn bulk(f: &Fixture, ids: &[&str]) -> Result<transaction_service::BulkCreated, ApiError> {
    let reqs = ids
        .iter()
        .enumerate()
        .map(|(i, id)| create_req(f, &format!("Bank {id}"), &format!("-{}.00", i + 1)).into())
        .collect();
    transaction_service::bulk_create_transactions(
        &f.pool,
        f.user_id,
        f.account_id,
        reqs,
        Some(BankSyncMetadata {
            bank_provider_id: f.provider_id,
            external_transaction_ids: ids.iter().map(|s| s.to_string()).collect(),
            links: vec![],
        }),
    )
    .await
}

#[tokio::test]
async fn bulk_import_twice_creates_no_duplicates_and_keeps_links() {
    let f = fixture("bank141l", later()).await;
    let first = bulk(&f, &["b-1", "b-2", "b-3"]).await.unwrap();
    assert_eq!(first.transactions.len(), 3);
    let original = links(&f);

    let second = bulk(&f, &["b-1", "b-2", "b-3", "b-4"]).await.unwrap();
    assert_eq!(second.transactions.len(), 1);
    assert_eq!(second.already_imported, vec![0, 1, 2]);
    assert_eq!(live_txn_ids(&f).len(), 4);
    for (k, v) in &original {
        assert_eq!(links(&f)[k], *v, "link for {k} must not be re-pointed");
    }
}

/// #183: a bank row linked to a transaction the user already had is imported as
/// far as the next sync is concerned, and no second transaction appears.
#[tokio::test]
async fn a_row_linked_to_an_existing_transaction_is_imported_on_the_next_sync() {
    let f = fixture("bank183a", later()).await;
    let by_hand = transaction_service::bulk_create_transactions(
        &f.pool,
        f.user_id,
        f.account_id,
        vec![create_req(&f, "By hand", "-10.50").into()],
        None,
    )
    .await
    .unwrap()
    .transactions[0]
        .id;
    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    assert_eq!(report.summary.new_transactions, 3);

    let done = transaction_service::bulk_create_transactions(
        &f.pool,
        f.user_id,
        f.account_id,
        vec![],
        Some(BankSyncMetadata {
            bank_provider_id: f.provider_id,
            external_transaction_ids: vec![],
            links: vec![BankLinkRequest {
                external_transaction_id: "tl-txn-1".into(),
                transaction_id: by_hand,
            }],
        }),
    )
    .await
    .unwrap();
    assert_eq!((done.linked, done.transactions.len()), (1, 0));

    let report = sync(&f, three_txns(), Race::None).await.unwrap();
    let imported: Vec<&str> = report
        .transactions
        .iter()
        .filter(|t| t.already_imported)
        .map(|t| t.external_id.as_str())
        .collect();
    assert_eq!(imported, ["tl-txn-1"]);
    assert_eq!(live_txn_ids(&f), [by_hand]);
}

#[tokio::test]
async fn bulk_import_rolls_back_when_a_record_write_fails() {
    let f = fixture("bank141m", later()).await;
    let too_long = "y".repeat(300);
    assert!(bulk(&f, &["b-ok", &too_long]).await.is_err());
    assert!(live_txn_ids(&f).is_empty(), "no unlinked imports");
    assert!(links(&f).is_empty());
}

#[tokio::test]
async fn bulk_import_refuses_another_users_connection() {
    let f = fixture("bank141n", later()).await;
    let other = fixture("bank141o", later()).await;
    let reqs = vec![create_req(&f, "Sneaky", "-1.00").into()];
    let err = transaction_service::bulk_create_transactions(
        &f.pool,
        f.user_id,
        f.account_id,
        reqs,
        Some(BankSyncMetadata {
            bank_provider_id: other.provider_id,
            external_transaction_ids: vec!["x-1".into()],
            links: vec![],
        }),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ApiError::NotFound(_)), "{err:?}");
    assert!(live_txn_ids(&f).is_empty());
}
