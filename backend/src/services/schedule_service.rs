//! Schedule orchestration shared by the API and the worker: building a
//! job's input from a schedule, and running a schedule on demand.

use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::{
        background_job::{BackgroundJob, NewBackgroundJob},
        schedule::Schedule,
    },
    repositories::background_job::BackgroundJobRepository,
    types::{JobStatus, JobType},
};

/// Default drift-detection lookback when the schedule does not set one.
pub const DEFAULT_DRIFT_LOOKBACK_DAYS: i64 = 7;

/// Default bank-sync lookback when the schedule does not set `lookback_days`.
pub const DEFAULT_BANK_SYNC_LOOKBACK_DAYS: i64 = 30;

/// Build the job input JSON from the schedule's `job_type` and `parameters`.
///
/// Every input carries `schedule_id` (which is how jobs link back to their
/// schedule).
/// - `DRIFT_DETECTION`: `start_date = now - lookback_days` (default 7) and
///   `end_date = now`.
/// - `BULK_SYNC`, `PORTFOLIO_SYNC`, `BANK_SYNC`: the schedule's parameters.
///   `BANK_SYNC` also gets `from_date = now - lookback_days` (default 30) and
///   `to_date = now`, so every run covers the chosen window.
pub fn build_job_input(schedule: &Schedule, now: DateTime<Utc>) -> serde_json::Value {
    let schedule_id = schedule.id.to_string();

    match schedule.job_type {
        JobType::DriftDetection => {
            let lookback_days = schedule
                .parameters
                .as_ref()
                .and_then(|p| p.get("lookback_days"))
                .and_then(|v| v.as_i64())
                .unwrap_or(DEFAULT_DRIFT_LOOKBACK_DAYS);

            serde_json::json!({
                "schedule_id": schedule_id,
                "start_date": (now - Duration::days(lookback_days)).to_rfc3339(),
                "end_date": now.to_rfc3339()
            })
        }
        JobType::BulkSync
        | JobType::PortfolioSync
        | JobType::BankSync
        | JobType::BankImport
        | JobType::PriceRefresh => {
            let mut input = schedule
                .parameters
                .clone()
                .filter(|p| p.is_object())
                .unwrap_or_else(|| serde_json::json!({}));
            if let Some(obj) = input.as_object_mut() {
                obj.insert(
                    "schedule_id".to_string(),
                    serde_json::Value::String(schedule_id),
                );
                if schedule.job_type == JobType::BankSync {
                    // A rolling window from each run's own `now`, always both ends.
                    let lookback_days = obj
                        .get("lookback_days")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(DEFAULT_BANK_SYNC_LOOKBACK_DAYS);
                    obj.insert(
                        "from_date".to_string(),
                        serde_json::Value::String(
                            (now - Duration::days(lookback_days)).to_rfc3339(),
                        ),
                    );
                    obj.insert(
                        "to_date".to_string(),
                        serde_json::Value::String(now.to_rfc3339()),
                    );
                }
            }
            input
        }
    }
}

/// Refuse job types that need somebody in front of them or run by themselves.
pub fn ensure_schedulable(job_type: JobType) -> Result<(), ApiError> {
    if job_type == JobType::BankImport {
        return Err(ApiError::BadRequest(
            "A bank import can't be scheduled, because it needs a review first. Schedule a bank sync instead."
                .to_string(),
        ));
    }
    if job_type == JobType::PriceRefresh {
        return Err(ApiError::BadRequest(
            "Prices already refresh once a day, so there is nothing to schedule.".to_string(),
        ));
    }
    Ok(())
}

/// The pending job a schedule run creates.
pub fn new_job_for(schedule: &Schedule, now: DateTime<Utc>) -> NewBackgroundJob {
    NewBackgroundJob {
        user_id: schedule.user_id,
        job_type: schedule.job_type,
        status: JobStatus::Pending,
        previous_job_id: None,
        input: Some(build_job_input(schedule, now)),
    }
}

/// Whether a due run of this schedule should be skipped instead of queued.
///
/// A `BANK_SYNC` schedule is skipped while its bank connection is not active
/// (consent expired, or disconnected): the bank would only refuse again, and
/// only the user can fix it by reconnecting. Runs resume on their own once the
/// connection is active again. A connection that no longer exists is not
/// skipped here, so the job still fails visibly.
pub async fn should_skip_run(pool: &DbPool, schedule: &Schedule) -> Result<bool, ApiError> {
    if schedule.job_type != JobType::BankSync {
        return Ok(false);
    }
    let Some(provider_id) = schedule
        .parameters
        .as_ref()
        .and_then(|p| p.get("bank_provider_id"))
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
    else {
        return Ok(false);
    };
    Ok(
        crate::repositories::bank_provider::find_by_id(pool, provider_id)
            .await?
            .is_some_and(|p| p.user_id == schedule.user_id && !p.is_active),
    )
}

/// Queue a job for the schedule now, without moving its `next_run_at`.
/// Works for paused schedules too. The caller has checked who owns the schedule.
///
/// `confirmed_writes` are the external writes the user confirmed (#114). Only a bulk sync
/// writes any.
pub fn run_now(
    pool: &DbPool,
    schedule: &Schedule,
    confirmed_writes: Option<Vec<String>>,
) -> Result<BackgroundJob, ApiError> {
    let mut new_job = new_job_for(schedule, Utc::now());
    if let (JobType::BulkSync, Some(tokens), Some(input)) =
        (schedule.job_type, confirmed_writes, new_job.input.as_mut())
    {
        input["confirmed_writes"] = serde_json::json!(tokens);
    }
    let job = BackgroundJobRepository::create_job(pool, new_job)?;
    tracing::info!(
        "Queued job {} ({:?}) from schedule {} on demand",
        job.id,
        schedule.job_type,
        schedule.id
    );
    Ok(job)
}
