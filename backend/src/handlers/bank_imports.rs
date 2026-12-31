//! Queueing bank imports (#57). Progress and results are read from `GET /jobs/:id`.

use axum::{
    Json,
    extract::{Extension, Path, State},
    http::StatusCode,
};
use uuid::Uuid;

use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::{
        BackgroundJob,
        bank_import::{BankImportRequest, StartBankImportResponse},
    },
    services::{bank_import_service, split_links},
};

fn accepted(
    (job, total_items): (BackgroundJob, usize),
) -> (StatusCode, Json<StartBankImportResponse>) {
    (
        StatusCode::ACCEPTED,
        Json(StartBankImportResponse {
            job_id: job.id,
            status: job.status,
            total_items,
        }),
    )
}

/// Queue the import of a bank sync's reviewed rows.
///
/// POST /api/v1/bank-providers/sync/:job_id/imports
pub async fn start_import(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(sync_job_id): Path<Uuid>,
    Json(mut body): Json<BankImportRequest>,
) -> Result<(StatusCode, Json<StartBankImportResponse>), ApiError> {
    let user_id = auth_context.user_id();
    // Rows of a sync that isn't the user's are refused by `start`, which knows the account.
    if let Some(account_id) = bank_import_service::account_of(&state.db, user_id, sync_job_id)? {
        let rows = body
            .transactions
            .iter_mut()
            .map(|row| {
                let look_for = split_links::row_for_create(&row.to_request(account_id));
                (look_for, &mut row.split_links)
            })
            .collect();
        split_links::check(&state, user_id, rows).await?;
    }
    bank_import_service::start(
        &state.db,
        user_id,
        sync_job_id,
        body,
        state.external_writes.tokens_for_job(),
    )
    .await
    .map(accepted)
}

/// Queue a new import with the rows a finished one did not get through.
///
/// POST /api/v1/bank-providers/imports/:job_id/retry
pub async fn retry_import(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(job_id): Path<Uuid>,
) -> Result<(StatusCode, Json<StartBankImportResponse>), ApiError> {
    bank_import_service::retry(
        &state.db,
        auth_context.user_id(),
        job_id,
        state.external_writes.tokens_for_job(),
    )
    .map(accepted)
}
