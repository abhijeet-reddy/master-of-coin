//! Bank sync lookback range (#132).
//!
//! Tests cover:
//! - TrueLayer `403 sca_exceeded` / `400 invalid_date_range` responses map to
//!   readable date-range errors (mocked provider bodies, no live calls)
//! - other provider errors keep their existing mapping
//! - a date-range error fails the sync with the readable reason (no silent clamp)
//! - the job error text drops HTTP-style prefixes for user-facing errors
//! - a range that ends before it starts is rejected
//! - scheduled bank syncs get an explicit rolling `from_date`/`to_date`

use chrono::{DateTime, Duration, TimeZone, Utc};
use master_of_coin_backend::errors::ApiError;
use master_of_coin_backend::models::schedule::Schedule;
use master_of_coin_backend::services::bank_provider::BankProviderError;
use master_of_coin_backend::services::bank_provider::truelayer::classify_data_api_error;
use master_of_coin_backend::services::bank_sync_service::{
    fetch_transactions_error, job_error_message, validate_sync_range,
};
use master_of_coin_backend::services::schedule_service::build_job_input;
use master_of_coin_backend::types::JobType;
use uuid::Uuid;

// Response bodies in the shape TrueLayer's Data API documents for errors.
const SCA_EXCEEDED: &str = r#"{"error":"sca_exceeded","error_description":"SCA exemption has expired. This resource is protected and should be accessed shortly after PSU Authentication.","error_details":{}}"#;
const INVALID_RANGE: &str = r#"{"error":"invalid_date_range","error_description":"Invalid date range provided.","error_details":{}}"#;

// ============================================================================
// classify_data_api_error
// ============================================================================

#[test]
fn sca_exceeded_maps_to_history_not_available() {
    let e = classify_data_api_error(403, SCA_EXCEEDED);
    assert!(matches!(e, BankProviderError::HistoryNotAvailable), "{e:?}");
    assert!(e.is_date_range_error());
    assert!(!e.is_retryable());
    let msg = e.to_string();
    assert!(msg.contains("90 days"), "{msg}");
    assert!(
        !msg.contains("sca_exceeded"),
        "no provider codes in the message: {msg}"
    );
}

#[test]
fn invalid_date_range_maps_to_invalid_date_range() {
    let e = classify_data_api_error(400, INVALID_RANGE);
    assert!(matches!(e, BankProviderError::InvalidDateRange), "{e:?}");
    assert!(e.is_date_range_error());
    assert!(!e.is_retryable());
    assert!(e.to_string().contains("shorter range"));
}

#[test]
fn other_provider_errors_keep_their_mapping() {
    // A 403 that is not sca_exceeded is not a date-range problem.
    let denied = classify_data_api_error(403, r#"{"error":"access_denied"}"#);
    assert!(matches!(denied, BankProviderError::ApiError(ref m) if m.starts_with("HTTP 403")));
    assert!(!denied.is_date_range_error());

    let expired = classify_data_api_error(401, r#"{"error":"invalid_token"}"#);
    assert!(matches!(expired, BankProviderError::TokenExpired));

    let unauth = classify_data_api_error(401, "not json");
    assert!(matches!(unauth, BankProviderError::AuthenticationFailed(_)));

    let limited = classify_data_api_error(429, r#"{"error":"provider_too_many_requests"}"#);
    assert!(matches!(limited, BankProviderError::RateLimited(None)));

    let other = classify_data_api_error(500, r#"{"error":"internal_server_error"}"#);
    assert!(
        matches!(other, BankProviderError::ApiError(ref m) if m.starts_with("HTTP 500 Internal Server Error"))
    );
}

// ============================================================================
// fetch_transactions_error + job_error_message
// ============================================================================

#[test]
fn date_range_error_fails_the_sync_with_a_readable_job_error() {
    let api = fetch_transactions_error(BankProviderError::HistoryNotAvailable);
    assert!(matches!(api, ApiError::BadRequest(_)), "{api:?}");
    let job = job_error_message(&api);
    assert!(
        job.starts_with("Bank sync failed: The bank only shares transactions older than 90 days"),
        "{job}"
    );
    assert!(!job.contains("Bad request"), "{job}");
    assert!(!job.contains("HTTP"), "{job}");

    let api = fetch_transactions_error(BankProviderError::InvalidDateRange);
    assert_eq!(
        job_error_message(&api),
        "Bank sync failed: The bank did not accept this date range. Sync a shorter range and try again."
    );
}

#[test]
fn other_fetch_errors_stay_internal() {
    let api = fetch_transactions_error(BankProviderError::ApiError("HTTP 503: down".into()));
    assert!(
        matches!(api, ApiError::InternalWithMessage(ref m) if m.contains("Failed to fetch transactions"))
    );
    assert!(job_error_message(&api).starts_with("Bank sync failed: Internal server error:"));
}

// ============================================================================
// validate_sync_range
// ============================================================================

#[test]
fn sync_range_must_start_before_it_ends() {
    let now = Utc::now();
    assert!(validate_sync_range(Some(now - Duration::days(90)), Some(now)).is_ok());
    assert!(validate_sync_range(None, None).is_ok());
    assert!(validate_sync_range(Some(now - Duration::days(30)), None).is_ok());
    assert!(matches!(
        validate_sync_range(Some(now), Some(now - Duration::days(1))),
        Err(ApiError::BadRequest(_))
    ));
    assert!(validate_sync_range(Some(now), Some(now)).is_err());
}

// ============================================================================
// build_job_input for scheduled bank syncs
// ============================================================================

fn bank_schedule(parameters: serde_json::Value) -> Schedule {
    let t = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
    Schedule {
        id: Uuid::new_v4(),
        user_id: Uuid::new_v4(),
        name: "Bank".into(),
        job_type: JobType::BankSync,
        cron_expr: "0 6 * * *".into(),
        parameters: Some(parameters),
        is_active: true,
        next_run_at: None,
        last_run_at: None,
        created_at: t,
        updated_at: t,
    }
}

fn date(input: &serde_json::Value, key: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(
        input[key]
            .as_str()
            .unwrap_or_else(|| panic!("{key} missing")),
    )
    .unwrap()
    .with_timezone(&Utc)
}

#[test]
fn scheduled_bank_sync_uses_the_chosen_lookback() {
    let now = Utc.with_ymd_and_hms(2026, 12, 21, 6, 0, 0).unwrap();
    let provider = Uuid::new_v4().to_string();
    let s = bank_schedule(serde_json::json!({ "bank_provider_id": provider, "lookback_days": 90 }));
    let input = build_job_input(&s, now);
    assert_eq!(input["bank_provider_id"], provider);
    assert_eq!(input["schedule_id"], s.id.to_string());
    assert_eq!(date(&input, "to_date"), now);
    assert_eq!(date(&input, "from_date"), now - Duration::days(90));
}

#[test]
fn scheduled_bank_sync_defaults_to_30_days_with_both_ends() {
    let now = Utc.with_ymd_and_hms(2026, 12, 21, 6, 0, 0).unwrap();
    let s = bank_schedule(serde_json::json!({ "bank_provider_id": Uuid::new_v4().to_string() }));
    let input = build_job_input(&s, now);
    assert_eq!(date(&input, "to_date"), now);
    assert_eq!(date(&input, "from_date"), now - Duration::days(30));
}

#[test]
fn other_sync_schedules_get_no_date_range() {
    let now = Utc::now();
    let mut s = bank_schedule(serde_json::json!({ "account_id": "x" }));
    s.job_type = JobType::PortfolioSync;
    let input = build_job_input(&s, now);
    assert!(input.get("from_date").is_none());
    assert!(input.get("to_date").is_none());
}
