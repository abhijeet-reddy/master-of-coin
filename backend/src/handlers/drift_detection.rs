use axum::{
    Json,
    extract::{Extension, Path, State},
    http::StatusCode,
};
use uuid::Uuid;

use crate::{
    AppState, DbPool,
    auth::context::AuthContext,
    errors::ApiError,
    models::{
        background_job::{BackgroundJob, NewBackgroundJob},
        drift_detection::{
            DriftDetectionJobResponse, DriftDetectionRequest, SetIgnoredRequest, StartJobResponse,
        },
    },
    repositories::background_job::BackgroundJobRepository,
    services::drift_ignore_service,
    types::{JobStatus, JobType},
};

/// Start a new drift detection job.
///
/// Creates a PENDING background job row. The worker binary (Phase 5) picks it up
/// and executes the actual drift detection logic.
///
/// POST /api/v1/drift-detection
pub async fn start_drift_detection(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(body): Json<DriftDetectionRequest>,
) -> Result<(StatusCode, Json<StartJobResponse>), ApiError> {
    let user_id = auth_context.user_id();

    tracing::info!(
        "Starting drift detection job for user {} ({} to {})",
        user_id,
        body.start_date,
        body.end_date,
    );

    let input = serde_json::to_value(&body).map_err(|e| {
        tracing::error!("Failed to serialize drift detection input: {}", e);
        ApiError::Internal
    })?;

    let new_job = NewBackgroundJob {
        user_id,
        job_type: JobType::DriftDetection,
        status: JobStatus::Pending,
        previous_job_id: None,
        input: Some(input),
    };

    let job = BackgroundJobRepository::create_job(&state.db, new_job)?;

    Ok((
        StatusCode::ACCEPTED,
        Json(StartJobResponse {
            job_id: job.id,
            status: JobStatus::Pending,
            message: "Drift detection job started".to_string(),
        }),
    ))
}

/// Get the status and result of a drift detection job.
///
/// Returns 404 if the job doesn't exist, belongs to another user, or is not
/// a drift detection job (security: don't reveal existence of other users' jobs).
///
/// GET /api/v1/drift-detection/:job_id
pub async fn get_drift_detection(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(job_id): Path<Uuid>,
) -> Result<Json<DriftDetectionJobResponse>, ApiError> {
    let user_id = auth_context.user_id();

    tracing::debug!(
        "Fetching drift detection job {} for user {}",
        job_id,
        user_id
    );

    let job = find_drift_job(&state.db, user_id, job_id)?;
    Ok(Json(job_response(&state.db, job).await?))
}

/// Ignore items of a drift report, or stop ignoring them.
///
/// Returns the report with the change applied. Nothing is sent to a provider.
///
/// PUT /api/v1/drift-detection/:job_id/ignored
pub async fn set_ignored(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(job_id): Path<Uuid>,
    Json(body): Json<SetIgnoredRequest>,
) -> Result<Json<DriftDetectionJobResponse>, ApiError> {
    let user_id = auth_context.user_id();
    if body.items.is_empty() {
        return Err(ApiError::Validation("Name at least one item".to_string()));
    }

    let job = find_drift_job(&state.db, user_id, job_id)?;
    let report = drift_ignore_service::report_of(&job)?.ok_or_else(|| {
        ApiError::BadRequest("This drift check has no report to ignore items of".to_string())
    })?;
    drift_ignore_service::set_ignored(&state.db, user_id, &report, &body.items, body.ignored)
        .await?;
    tracing::info!(
        "User {} set ignored={} on {} items of drift job {}",
        user_id,
        body.ignored,
        body.items.len(),
        job_id
    );

    Ok(Json(job_response(&state.db, job).await?))
}

/// The user's drift job. Another user's job, or a job of another type, reads as missing.
fn find_drift_job(pool: &DbPool, user_id: Uuid, job_id: Uuid) -> Result<BackgroundJob, ApiError> {
    BackgroundJobRepository::find_by_id(pool, job_id)?
        .filter(|job| job.user_id == user_id && job.job_type == JobType::DriftDetection)
        .ok_or_else(|| ApiError::NotFound("Job not found".to_string()))
}

/// The job with its report, once finished, as the user's ignored items leave it.
async fn job_response(
    pool: &DbPool,
    mut job: BackgroundJob,
) -> Result<DriftDetectionJobResponse, ApiError> {
    drift_ignore_service::mark_ignored(pool, job.user_id, std::slice::from_mut(&mut job)).await?;
    let result = drift_ignore_service::report_of(&job)?;
    Ok(DriftDetectionJobResponse {
        job_id: job.id,
        status: job.status,
        created_at: job.created_at,
        started_at: job.started_at,
        completed_at: job.completed_at,
        result,
        error: job.error,
    })
}

/// Retry a failed drift detection job.
///
/// Creates a new PENDING job with the same input and a reference to the original
/// job via `previous_job_id`. Only FAILED jobs can be retried.
///
/// POST /api/v1/drift-detection/:job_id/retry
pub async fn retry_drift_detection(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(job_id): Path<Uuid>,
) -> Result<(StatusCode, Json<StartJobResponse>), ApiError> {
    let user_id = auth_context.user_id();

    tracing::info!(
        "Retrying drift detection job {} for user {}",
        job_id,
        user_id
    );

    let original_job = BackgroundJobRepository::find_by_id(&state.db, job_id)?
        .ok_or_else(|| ApiError::NotFound("Job not found".to_string()))?;

    // Security: don't reveal existence of other users' jobs
    if original_job.user_id != user_id {
        return Err(ApiError::NotFound("Job not found".to_string()));
    }

    // Only allow retrying drift detection jobs
    if original_job.job_type != JobType::DriftDetection {
        return Err(ApiError::NotFound("Job not found".to_string()));
    }

    // Only FAILED jobs can be retried
    if original_job.status != JobStatus::Failed {
        return Err(ApiError::BadRequest(
            "Only FAILED jobs can be retried".to_string(),
        ));
    }

    let new_job = NewBackgroundJob {
        user_id,
        job_type: JobType::DriftDetection,
        status: JobStatus::Pending,
        previous_job_id: Some(original_job.id),
        input: original_job.input,
    };

    let job = BackgroundJobRepository::create_job(&state.db, new_job)?;

    Ok((
        StatusCode::ACCEPTED,
        Json(StartJobResponse {
            job_id: job.id,
            status: JobStatus::Pending,
            message: "Drift detection job started".to_string(),
        }),
    ))
}
