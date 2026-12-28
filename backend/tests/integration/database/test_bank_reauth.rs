//! Expired bank consent → reconnect prompt (#140).
//!
//! Tests cover:
//! - classification: `403 access_denied` (with the bank's U028 inside) and a
//!   refresh `400 invalid_grant` need the user to reconnect; `503 provider_error`
//!   stays transient
//! - the failed job shows a plain message, no raw JSON or "Internal server error"
//! - a refused sync flags the connection as expired (`is_active = false`,
//!   `disconnected_at` NULL) and scheduled bank syncs skip it
//! - reconnecting an expired connection uses the provider's reauth link (falls
//!   back to the connect flow when refused), relinks the same bank account,
//!   queues a catch-up sync from the last sync, and creates no duplicates
//! - the consent expiry is stored on connect and sync, and in its last 7 days
//!   reconnecting renews the connection the same way (#169)
//!
//! The bank is a mock `BankProvider`.

use super::common;
use async_trait::async_trait;
use bigdecimal::BigDecimal;
use chrono::{DateTime, Duration, Utc};
use diesel::prelude::*;
use master_of_coin_backend::{
    DbPool,
    errors::ApiError,
    models::{BankProviderRecord, NewAccount, bank_sync::BankSyncReport, schedule::NewSchedule},
    repositories::{self, background_job::BackgroundJobRepository, schedule::ScheduleRepository},
    schema::bank_providers,
    services::{
        bank_provider::{
            BankAccount, BankBalance, BankProvider, BankProviderError, BankTokens, BankTransaction,
            truelayer::{
                classify_data_api_error, classify_token_refresh_error, parse_consent_expiry,
            },
        },
        bank_sync_service::{self, fetch_transactions_error, job_error_message},
        schedule_service,
    },
    types::{AccountType, BankProviderType, CurrencyCode, JobType},
    utils::encryption,
};
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const EXT_ACCOUNT: &str = "ext-acc-140";
const REDIRECT: &str = "https://app.example/api/v1/bank-providers/truelayer/callback";

/// The body seen on the issue's account (shortened): TrueLayer's
/// `access_denied` with the bank's own U028 code inside.
const ACCESS_DENIED_U028: &str = r#"{"error":"access_denied","error_description":"Provider error","error_details":{"provider_error":{"Code":"403 Forbidden","Errors":[{"ErrorCode":"U028","Message":"SCA Active check failed"}]}}}"#;

// ============================================================================
// Classification (no database)
// ============================================================================

#[test]
fn access_denied_with_u028_requires_reauth() {
    let e = classify_data_api_error(403, ACCESS_DENIED_U028);
    assert!(matches!(e, BankProviderError::ReauthRequired), "{e:?}");
    assert!(e.is_reauth_required());
    assert!(!e.is_retryable(), "a refused consent is never retried");
    assert!(!e.is_date_range_error());

    let bare = classify_data_api_error(403, r#"{"error":"access_denied"}"#);
    assert!(
        matches!(bare, BankProviderError::ReauthRequired),
        "{bare:?}"
    );
}

#[test]
fn refresh_invalid_grant_requires_reauth() {
    let e = classify_token_refresh_error(
        400,
        r#"{"error":"invalid_grant","error_description":"Refresh token expired"}"#,
    );
    assert!(matches!(e, BankProviderError::ReauthRequired), "{e:?}");

    // Other refusals still count as an expired token (deactivated either way).
    let other = classify_token_refresh_error(401, r#"{"error":"invalid_client"}"#);
    assert!(
        matches!(other, BankProviderError::TokenExpired),
        "{other:?}"
    );
}

#[test]
fn provider_error_503_stays_transient() {
    let e = classify_data_api_error(503, r#"{"error":"provider_error"}"#);
    assert!(matches!(e, BankProviderError::ProviderUnavailable), "{e:?}");
    assert!(e.is_retryable());
    assert!(!e.is_reauth_required());

    let e500 = classify_data_api_error(500, r#"{"error":"internal_server_error"}"#);
    assert!(matches!(e500, BankProviderError::ProviderUnavailable));

    let refresh = classify_token_refresh_error(503, r#"{"error":"provider_error"}"#);
    assert!(matches!(refresh, BankProviderError::ProviderUnavailable));
}

#[test]
fn reauth_job_error_is_plain() {
    let job = job_error_message(&fetch_transactions_error(classify_data_api_error(
        403,
        ACCESS_DENIED_U028,
    )));
    assert_eq!(
        job,
        "Bank sync failed: Your bank needs you to confirm access again. Reconnect the bank to keep syncing."
    );

    let down = job_error_message(&fetch_transactions_error(
        BankProviderError::ProviderUnavailable,
    ));
    assert_eq!(
        down,
        "Bank sync failed: The bank is temporarily unavailable. Try the sync again later."
    );
}

// ============================================================================
// Mock bank
// ============================================================================

#[derive(Clone, Copy, PartialEq)]
enum Fetch {
    Ok,
    /// The Data API answers `403 access_denied`.
    Denied,
}

struct MockBank {
    txns: Vec<BankTransaction>,
    fetch: Fetch,
    /// Refresh answers `400 invalid_grant` (ReauthRequired) instead of tokens.
    refresh_refused: bool,
    /// `Some(url)`: the reauth link; `None`: reauth is refused.
    reauth_url: Option<String>,
    /// Bank account ids returned after the code exchange.
    accounts: Vec<String>,
    /// The consent expiry the bank reports; `None`: the request fails.
    consent: Option<Option<DateTime<Utc>>>,
    /// Refresh tokens the reauth link was asked for.
    reauth_calls: Mutex<Vec<String>>,
}

impl MockBank {
    fn new() -> Self {
        Self {
            txns: three_txns(),
            fetch: Fetch::Ok,
            refresh_refused: false,
            reauth_url: None,
            accounts: vec![EXT_ACCOUNT.to_string()],
            consent: None,
            reauth_calls: Mutex::new(vec![]),
        }
    }
}

#[async_trait]
impl BankProvider for MockBank {
    fn provider_type(&self) -> BankProviderType {
        BankProviderType::TrueLayer
    }

    fn generate_auth_url(&self, state: &str, _: &str) -> Result<String, BankProviderError> {
        Ok(format!("https://connect.example/?state={state}"))
    }

    async fn exchange_code(&self, _: &str, _: &str) -> Result<BankTokens, BankProviderError> {
        Ok(BankTokens {
            access_token: "token-after-reauth".into(),
            refresh_token: Some("refresh-1".into()),
            expires_at: Some(Utc::now() + Duration::hours(1)),
        })
    }

    async fn refresh_token(&self, _: &str) -> Result<BankTokens, BankProviderError> {
        if self.refresh_refused {
            return Err(BankProviderError::ReauthRequired);
        }
        Ok(BankTokens {
            access_token: "refreshed-token".into(),
            refresh_token: Some("refresh-1".into()),
            expires_at: Some(Utc::now() + Duration::hours(1)),
        })
    }

    async fn generate_reauth_url(
        &self,
        refresh_token: &str,
        state: &str,
        _: &str,
    ) -> Result<String, BankProviderError> {
        self.reauth_calls
            .lock()
            .unwrap()
            .push(refresh_token.to_string());
        match &self.reauth_url {
            Some(url) => Ok(format!("{url}?state={state}")),
            None => Err(BankProviderError::ApiError(
                "Reauth link refused: HTTP 400".into(),
            )),
        }
    }

    async fn fetch_consent_expiry(
        &self,
        _: &str,
    ) -> Result<Option<DateTime<Utc>>, BankProviderError> {
        self.consent.ok_or(BankProviderError::ProviderUnavailable)
    }

    async fn fetch_accounts(&self, _: &str) -> Result<Vec<BankAccount>, BankProviderError> {
        Ok(self
            .accounts
            .iter()
            .map(|id| BankAccount {
                account_id: id.clone(),
                display_name: "Current".into(),
                account_type: "TRANSACTION".into(),
                currency: "GBP".into(),
                account_number: None,
                sort_code: None,
            })
            .collect())
    }

    async fn fetch_transactions(
        &self,
        _: &str,
        _: &str,
        _: DateTime<Utc>,
        _: DateTime<Utc>,
    ) -> Result<Vec<BankTransaction>, BankProviderError> {
        match self.fetch {
            Fetch::Ok => Ok(self.txns.clone()),
            Fetch::Denied => Err(classify_data_api_error(403, ACCESS_DENIED_U028)),
        }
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

fn bank_txn(id: &str, amount: &str) -> BankTransaction {
    BankTransaction {
        transaction_id: id.to_string(),
        description: format!("Shop {id}"),
        amount: BigDecimal::from_str(amount).unwrap(),
        currency: "GBP".into(),
        timestamp: Utc::now() - Duration::days(2),
        transaction_type: "DEBIT".into(),
        merchant_name: None,
        category: None,
    }
}

fn three_txns() -> Vec<BankTransaction> {
    vec![
        bank_txn("tl140-1", "-10.50"),
        bank_txn("tl140-2", "-20.25"),
        bank_txn("tl140-3", "-30.75"),
    ]
}

/// User, CHECKING account and a connected, linked bank connection.
async fn fixture(label: &str) -> Fixture {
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
            currency: CurrencyCode::Gbp,
            notes: None,
        },
    )
    .await
    .unwrap();
    let provider = bank_sync_service::store_connection(
        &pool,
        user.id,
        account.id,
        creds("token-1", Utc::now() + Duration::hours(1)),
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

fn providers(bank: MockBank) -> HashMap<BankProviderType, Arc<dyn BankProvider>> {
    let mut map: HashMap<BankProviderType, Arc<dyn BankProvider>> = HashMap::new();
    map.insert(BankProviderType::TrueLayer, Arc::new(bank));
    map
}

async fn sync(f: &Fixture, bank: MockBank) -> Result<BankSyncReport, ApiError> {
    bank_sync_service::sync_bank_transactions(
        &f.pool,
        &providers(bank),
        f.user_id,
        f.provider_id,
        None,
        None,
    )
    .await
}

async fn provider(f: &Fixture) -> BankProviderRecord {
    repositories::bank_provider::find_by_id(&f.pool, f.provider_id)
        .await
        .unwrap()
        .expect("the connection row must still exist")
}

/// Connection rows for the fixture account.
fn connection_count(f: &Fixture) -> i64 {
    let mut conn = f.pool.get().unwrap();
    bank_providers::table
        .filter(bank_providers::account_id.eq(f.account_id))
        .count()
        .get_result(&mut conn)
        .unwrap()
}

/// Sync once, import everything, then have the bank refuse the consent.
async fn imported_then_expired(label: &str) -> Fixture {
    let f = fixture(label).await;
    let report = sync(&f, MockBank::new()).await.unwrap();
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
        &report,
        &ids,
    )
    .await
    .unwrap();

    let err = sync(
        &f,
        MockBank {
            fetch: Fetch::Denied,
            ..MockBank::new()
        },
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ApiError::BadRequest(_)), "{err:?}");
    f
}

// ============================================================================
// Refused consent flags the connection
// ============================================================================

#[tokio::test]
async fn access_denied_flags_the_connection_with_a_plain_job_error() {
    let f = fixture("bank140a").await;
    let err = sync(
        &f,
        MockBank {
            fetch: Fetch::Denied,
            ..MockBank::new()
        },
    )
    .await
    .unwrap_err();

    let job = job_error_message(&err);
    assert_eq!(
        job,
        "Bank sync failed: Your bank needs you to confirm access again. Reconnect the bank to keep syncing."
    );
    for raw in [
        "Internal server error",
        "{",
        "U028",
        "access_denied",
        "HTTP",
    ] {
        assert!(!job.contains(raw), "no raw provider text in the job: {job}");
    }

    let row = provider(&f).await;
    assert!(!row.is_active, "flagged");
    assert!(row.disconnected_at.is_none(), "expired, not disconnected");
    assert!(
        !row.credentials.is_null(),
        "the refresh token is kept for reauth"
    );
    assert!(bank_sync_service::needs_reauth(&row));
    assert_eq!(
        row.external_account_id.as_deref(),
        Some(EXT_ACCOUNT),
        "the linked bank account is kept"
    );
}

#[tokio::test]
async fn refresh_invalid_grant_flags_the_connection() {
    let f = fixture("bank140b").await;
    repositories::bank_provider::reconnect(
        &f.pool,
        f.provider_id,
        creds("token-1", Utc::now() - Duration::hours(1)),
    )
    .await
    .unwrap();
    repositories::bank_provider::update_external_account_id(&f.pool, f.provider_id, EXT_ACCOUNT)
        .await
        .unwrap();

    let err = sync(
        &f,
        MockBank {
            refresh_refused: true,
            ..MockBank::new()
        },
    )
    .await
    .unwrap_err();
    assert!(
        job_error_message(&err).contains("confirm access again"),
        "{err:?}"
    );
    assert!(bank_sync_service::needs_reauth(&provider(&f).await));
}

// ============================================================================
// Scheduled syncs skip a flagged connection
// ============================================================================

fn bank_schedule(f: &Fixture, provider_id: Uuid, job_type: JobType) -> NewSchedule {
    NewSchedule {
        user_id: f.user_id,
        name: "Daily bank sync".into(),
        job_type,
        cron_expr: "0 6 * * *".into(),
        parameters: Some(serde_json::json!({ "bank_provider_id": provider_id.to_string() })),
        is_active: true,
        next_run_at: Some(Utc::now() - Duration::minutes(1)),
    }
}

#[tokio::test]
async fn scheduled_bank_sync_skips_an_expired_connection() {
    let f = fixture("bank140c").await;
    let schedule =
        ScheduleRepository::create(&f.pool, bank_schedule(&f, f.provider_id, JobType::BankSync))
            .unwrap();
    let other = ScheduleRepository::create(
        &f.pool,
        bank_schedule(&f, f.provider_id, JobType::DriftDetection),
    )
    .unwrap();

    assert!(
        !schedule_service::should_skip_run(&f.pool, &schedule)
            .await
            .unwrap(),
        "an active connection syncs on schedule"
    );

    sync(
        &f,
        MockBank {
            fetch: Fetch::Denied,
            ..MockBank::new()
        },
    )
    .await
    .unwrap_err();
    assert!(
        schedule_service::should_skip_run(&f.pool, &schedule)
            .await
            .unwrap(),
        "an expired connection is skipped"
    );
    assert!(
        !schedule_service::should_skip_run(&f.pool, &other)
            .await
            .unwrap(),
        "other job types are never skipped"
    );

    // Skipping moves the schedule on without a job or a last run.
    let next = Utc::now() + Duration::days(1);
    ScheduleRepository::skip_run(&f.pool, schedule.id, next).unwrap();
    let after = ScheduleRepository::find_by_id(&f.pool, schedule.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        after.next_run_at.map(|t| t.timestamp()),
        Some(next.timestamp())
    );
    assert!(after.last_run_at.is_none());
    assert!(
        ScheduleRepository::find_jobs_by_schedule(&f.pool, schedule.id, 10)
            .unwrap()
            .is_empty()
    );

    // Reconnecting resumes the schedule.
    bank_sync_service::store_connection(
        &f.pool,
        f.user_id,
        f.account_id,
        creds("token-2", Utc::now() + Duration::hours(1)),
    )
    .await
    .unwrap();
    assert!(
        !schedule_service::should_skip_run(&f.pool, &schedule)
            .await
            .unwrap()
    );
}

// ============================================================================
// Reconnect: reauth link, relink, catch-up sync, no duplicates
// ============================================================================

#[tokio::test]
async fn reconnect_link_uses_reauth_for_an_expired_connection() {
    let f = imported_then_expired("bank140d").await;

    let bank = MockBank {
        reauth_url: Some("https://bank.example/reauth".into()),
        ..MockBank::new()
    };
    let (url, state) =
        bank_sync_service::auth_url_for(&f.pool, &bank, f.user_id, f.account_id, REDIRECT)
            .await
            .unwrap();
    assert_eq!(url, format!("https://bank.example/reauth?state={state}"));
    assert_eq!(
        bank.reauth_calls.lock().unwrap().as_slice(),
        ["refresh-1".to_string()],
        "the stored refresh token is used"
    );

    // Reauth refused (non-UK bank, or past the window): the connect flow.
    let refused = MockBank::new();
    let (url, state) =
        bank_sync_service::auth_url_for(&f.pool, &refused, f.user_id, f.account_id, REDIRECT)
            .await
            .unwrap();
    assert_eq!(url, format!("https://connect.example/?state={state}"));
}

#[tokio::test]
async fn connect_link_skips_reauth_for_active_and_disconnected_connections() {
    let f = fixture("bank140e").await;
    let bank = MockBank {
        reauth_url: Some("https://bank.example/reauth".into()),
        ..MockBank::new()
    };
    let (url, _) =
        bank_sync_service::auth_url_for(&f.pool, &bank, f.user_id, f.account_id, REDIRECT)
            .await
            .unwrap();
    assert!(url.starts_with("https://connect.example/"), "{url}");

    repositories::bank_provider::disconnect(&f.pool, f.provider_id)
        .await
        .unwrap();
    let (url, _) =
        bank_sync_service::auth_url_for(&f.pool, &bank, f.user_id, f.account_id, REDIRECT)
            .await
            .unwrap();
    assert!(url.starts_with("https://connect.example/"), "{url}");
    assert!(bank.reauth_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn reauth_relinks_queues_a_catch_up_and_creates_no_duplicates() {
    let f = imported_then_expired("bank140f").await;
    let last_sync = provider(&f).await.last_sync_at.expect("synced once");

    let job_id = bank_sync_service::complete_oauth_callback(
        &f.pool,
        &MockBank::new(),
        f.user_id,
        f.account_id,
        "code",
        REDIRECT,
    )
    .await
    .unwrap()
    .expect("a catch-up sync is queued");

    let row = provider(&f).await;
    assert_eq!(row.id, f.provider_id, "same connection");
    assert!(row.is_active, "flag cleared");
    assert!(row.disconnected_at.is_none());
    assert_eq!(row.external_account_id.as_deref(), Some(EXT_ACCOUNT));
    assert_eq!(connection_count(&f), 1, "no second connection");

    let job = BackgroundJobRepository::find_by_id(&f.pool, job_id)
        .unwrap()
        .unwrap();
    assert_eq!(job.job_type, JobType::BankSync);
    assert_eq!(job.user_id, f.user_id);
    let input = job.input.unwrap();
    assert_eq!(input["bank_provider_id"], f.provider_id.to_string());
    let from = DateTime::parse_from_rfc3339(input["from_date"].as_str().unwrap())
        .unwrap()
        .with_timezone(&Utc);
    assert_eq!(
        from.timestamp(),
        (last_sync - Duration::days(3)).timestamp(),
        "catches up from shortly before the last sync"
    );

    // Sync resumes, and everything imported before is still recognised.
    let report = sync(&f, MockBank::new()).await.unwrap();
    assert_eq!(report.summary.total_fetched, 3);
    assert_eq!(report.summary.already_imported, 3);
    assert_eq!(report.summary.new_transactions, 0);
}

#[tokio::test]
async fn reauth_without_the_old_bank_account_asks_to_pick_again() {
    let f = imported_then_expired("bank140g").await;
    let job = bank_sync_service::complete_oauth_callback(
        &f.pool,
        &MockBank {
            accounts: vec!["some-other-account".into()],
            ..MockBank::new()
        },
        f.user_id,
        f.account_id,
        "code",
        REDIRECT,
    )
    .await
    .unwrap();
    assert!(job.is_none());
    let row = provider(&f).await;
    assert!(row.is_active);
    assert!(row.external_account_id.is_none(), "the user picks it again");
}

#[tokio::test]
async fn reconnect_after_a_disconnect_still_asks_to_pick() {
    let f = fixture("bank140h").await;
    repositories::bank_provider::disconnect(&f.pool, f.provider_id)
        .await
        .unwrap();
    let job = bank_sync_service::complete_oauth_callback(
        &f.pool,
        &MockBank::new(),
        f.user_id,
        f.account_id,
        "code",
        REDIRECT,
    )
    .await
    .unwrap();
    assert!(job.is_none(), "only an expired connection is caught up");
    let row = provider(&f).await;
    assert!(row.is_active);
    assert!(row.external_account_id.is_none());
}

// ============================================================================
// Consent expiry: stored, warned about in the last 7 days, renewed early (#169)
// ============================================================================

/// Whole seconds, so the value survives Postgres' microsecond precision.
fn in_days(days: i64) -> DateTime<Utc> {
    DateTime::from_timestamp((Utc::now() + Duration::days(days)).timestamp(), 0).unwrap()
}

fn bank_with_consent(expires: DateTime<Utc>) -> MockBank {
    MockBank {
        consent: Some(Some(expires)),
        reauth_url: Some("https://bank.example/reauth".into()),
        ..MockBank::new()
    }
}

#[test]
fn consent_expiry_is_read_from_the_connection_metadata() {
    let me = |at: serde_json::Value| serde_json::json!({ "results": [{ "client_id": "test", "consent_status": "Authorised", "consent_expires_at": at }] });
    let want = DateTime::parse_from_rfc3339("2027-03-24T14:44:40.077Z")
        .unwrap()
        .with_timezone(&Utc);
    assert_eq!(
        parse_consent_expiry(&me("2027-03-24T14:44:40.077Z".into())),
        Some(want)
    );
    assert_eq!(
        parse_consent_expiry(&me("2027-03-24T14:44:40.077".into())),
        Some(want),
        "no offset means UTC"
    );
    assert_eq!(parse_consent_expiry(&me("soon".into())), None);
    assert_eq!(parse_consent_expiry(&me(serde_json::Value::Null)), None);
    assert_eq!(
        parse_consent_expiry(&serde_json::json!({ "results": [] })),
        None
    );
}

#[tokio::test]
async fn sync_stores_the_consent_expiry_and_a_failed_read_keeps_it() {
    let f = fixture("bank169a").await;
    assert!(provider(&f).await.consent_expires_at.is_none());

    let first = in_days(60);
    sync(&f, bank_with_consent(first)).await.unwrap();
    assert_eq!(provider(&f).await.consent_expires_at, Some(first));

    // The bank not answering never fails the sync or loses the date.
    sync(&f, MockBank::new()).await.unwrap();
    assert_eq!(provider(&f).await.consent_expires_at, Some(first));

    let moved = in_days(80);
    sync(&f, bank_with_consent(moved)).await.unwrap();
    assert_eq!(provider(&f).await.consent_expires_at, Some(moved));

    let row = repositories::bank_provider::disconnect(&f.pool, f.provider_id)
        .await
        .unwrap();
    assert!(row.consent_expires_at.is_none(), "no consent left");
}

#[tokio::test]
async fn an_old_consent_expiry_never_lands_on_a_reconnected_row() {
    let f = fixture("bank169b").await;
    let before = provider(&f).await;
    bank_sync_service::store_connection(
        &f.pool,
        f.user_id,
        f.account_id,
        creds("token-2", Utc::now() + Duration::hours(1)),
    )
    .await
    .unwrap();
    let written = repositories::bank_provider::update_consent_expiry(
        &f.pool,
        f.provider_id,
        before.credentials_version,
        Some(in_days(2)),
    )
    .await
    .unwrap();
    assert!(!written);
    assert!(provider(&f).await.consent_expires_at.is_none());
}

#[tokio::test]
async fn reconnect_is_due_only_in_the_last_seven_days() {
    let f = fixture("bank169c").await;
    let mut row = provider(&f).await;
    let now = Utc::now();
    assert!(!row.reconnect_due(now), "date not known");

    row.consent_expires_at = Some(now + Duration::days(7) + Duration::seconds(1));
    assert!(!row.reconnect_due(now), "more than 7 days left");
    row.consent_expires_at = Some(now + Duration::days(7));
    assert!(row.reconnect_due(now));
    row.consent_expires_at = Some(now - Duration::hours(1));
    assert!(row.reconnect_due(now), "lapsed, but no sync noticed yet");

    row.is_active = false;
    assert!(
        !row.reconnect_due(now),
        "expired or disconnected is its own state"
    );
}

#[tokio::test]
async fn reconnecting_early_keeps_the_connection_and_moves_the_expiry() {
    let f = fixture("bank169d").await;
    let report = sync(&f, bank_with_consent(in_days(3))).await.unwrap();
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
        &report,
        &ids,
    )
    .await
    .unwrap();

    let renewed = in_days(90);
    let bank = bank_with_consent(renewed);
    let (url, _) =
        bank_sync_service::auth_url_for(&f.pool, &bank, f.user_id, f.account_id, REDIRECT)
            .await
            .unwrap();
    assert!(url.starts_with("https://bank.example/reauth"), "{url}");

    let job = bank_sync_service::complete_oauth_callback(
        &f.pool,
        &bank,
        f.user_id,
        f.account_id,
        "code",
        REDIRECT,
    )
    .await
    .unwrap();
    assert!(job.is_some(), "a catch-up sync is queued");

    let row = provider(&f).await;
    assert_eq!(row.id, f.provider_id, "same connection");
    assert!(row.is_active);
    assert_eq!(row.external_account_id.as_deref(), Some(EXT_ACCOUNT));
    assert_eq!(row.consent_expires_at, Some(renewed), "the date moved");
    assert!(!row.reconnect_due(Utc::now()), "the prompt goes away");
    assert_eq!(connection_count(&f), 1);

    let report = sync(&f, bank).await.unwrap();
    assert_eq!(report.summary.already_imported, 3, "import history is kept");
    assert_eq!(report.summary.new_transactions, 0);
}

#[tokio::test]
async fn an_active_connection_far_from_expiry_uses_the_connect_flow() {
    let f = fixture("bank169e").await;
    let bank = bank_with_consent(in_days(60));
    sync(&f, bank_with_consent(in_days(60))).await.unwrap();
    let (url, _) =
        bank_sync_service::auth_url_for(&f.pool, &bank, f.user_id, f.account_id, REDIRECT)
            .await
            .unwrap();
    assert!(url.starts_with("https://connect.example/"), "{url}");
    assert!(bank.reauth_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_first_connection_stores_its_consent_expiry() {
    let f = fixture("bank169f").await;
    {
        let mut conn = f.pool.get().unwrap();
        diesel::delete(bank_providers::table.find(f.provider_id))
            .execute(&mut conn)
            .unwrap();
    }
    let expires = in_days(90);
    bank_sync_service::complete_oauth_callback(
        &f.pool,
        &bank_with_consent(expires),
        f.user_id,
        f.account_id,
        "code",
        REDIRECT,
    )
    .await
    .unwrap();
    let row = repositories::bank_provider::find_by_account_id(&f.pool, f.account_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.consent_expires_at, Some(expires));
}
