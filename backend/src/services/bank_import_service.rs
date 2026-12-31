//! Importing reviewed bank transactions as a background job (#57).
//!
//! The API checks the reviewed rows and queues them; the worker writes them in batches
//! and saves what it did after each one. Every batch goes through
//! `repositories::bank_sync::import_linked`, which skips rows that are already imported,
//! so running a row twice (a retry, a double submit) never creates it twice.
//!
//! A row's splits are saved with it, then sent to their split provider the way saving a
//! transaction does (#367). A job started from the web app sends only what the user
//! confirmed (#114).

use std::collections::HashSet;

use uuid::Uuid;

use crate::DbPool;
use crate::errors::{ApiError, ApiResult};
use crate::models::BankLinkRequest;
use crate::models::background_job::{BackgroundJob, NewBackgroundJob};
use crate::models::bank_import::{
    BankImportInput, BankImportItem, BankImportReport, BankImportRequest, BankImportRow,
    BankImportStatus, BankImportSummary,
};
use crate::models::bank_sync::BankSyncReport;
use crate::repositories;
use crate::repositories::background_job::BackgroundJobRepository;
use crate::repositories::bank_sync::{
    ImportOutcomes, LinkExistingRow, LinkRefusal, LinkedImportOutcome, LinkedImportRow, RowFailure,
};
use crate::repositories::transfer::CreatedRow;
use crate::services::bulk_sync_service::MISMATCH_KEPT;
use crate::services::external_writes::{ConfirmedWrites, guard::GuardedProvider};
use crate::services::split_sync_service::SplitSyncService;
use crate::services::transaction_service;
use crate::types::{JobStatus, JobType};
use crate::utils::decimal::money_string;

/// Rows written, and progress saved, at a time.
const BATCH: usize = 50;

const ROW_FAULT: &str = "This row could not be saved because of a server error.";
const SYNC_FAULT: &str =
    "The split could not be sent because of a server error. Open the transaction to try again.";
const JOB_FAULT: &str =
    "The import stopped because of a server error. Retry to import the rows that are left.";

// ─── Starting ────────────────────────────────────────────────────────

/// Check the reviewed rows of a finished bank sync and queue their import.
///
/// Mistakes the user can fix are refused here, before a job exists. `confirmed_writes`
/// are the external writes the user confirmed, when they were asked.
pub async fn start(
    pool: &DbPool,
    user_id: Uuid,
    sync_job_id: Uuid,
    request: BankImportRequest,
    confirmed_writes: Option<Vec<String>>,
) -> ApiResult<(BackgroundJob, usize)> {
    if request.transactions.is_empty() && request.links.is_empty() {
        return Err(ApiError::Validation(
            "Pick at least one bank transaction to import.".to_string(),
        ));
    }

    let sync_job = own_job(pool, user_id, sync_job_id, JobType::BankSync)?;
    let report: BankSyncReport = match (sync_job.status, sync_job.result) {
        (JobStatus::Completed, Some(result)) => serde_json::from_value(result).map_err(|e| {
            tracing::error!("Unreadable bank sync report {}: {}", sync_job_id, e);
            ApiError::Internal
        })?,
        _ => {
            return Err(ApiError::BadRequest(
                "This bank sync has not finished.".to_string(),
            ));
        }
    };

    let fetched: HashSet<&str> = report
        .transactions
        .iter()
        .map(|t| t.external_id.as_str())
        .collect();
    if let Some(unknown) =
        external_ids(&request.transactions, &request.links).find(|id| !fetched.contains(id))
    {
        return Err(ApiError::Validation(format!(
            "Bank transaction {unknown} is not part of this bank sync."
        )));
    }

    let bank_provider_id = Uuid::parse_str(&report.bank_provider_id).map_err(|_| {
        tracing::error!("Bank sync report {} names no connection", sync_job_id);
        ApiError::Internal
    })?;
    let provider = repositories::bank_provider::find_by_id(pool, bank_provider_id)
        .await?
        .filter(|p| p.user_id == user_id)
        .ok_or_else(|| ApiError::NotFound("Bank connection not found".to_string()))?;

    transaction_service::check_bank_rows(pool, user_id, provider.account_id, &request.transactions)
        .await?;

    queue(
        pool,
        user_id,
        None,
        BankImportInput {
            bank_provider_id,
            account_id: provider.account_id,
            sync_job_id,
            transactions: request.transactions,
            links: request.links,
            confirmed_writes,
        },
    )
}

/// Queue a new job with the rows a finished import did not get through.
pub fn retry(
    pool: &DbPool,
    user_id: Uuid,
    job_id: Uuid,
    confirmed_writes: Option<Vec<String>>,
) -> ApiResult<(BackgroundJob, usize)> {
    let job = own_job(pool, user_id, job_id, JobType::BankImport)?;
    if !job.status.is_terminal() {
        return Err(ApiError::BadRequest(
            "This import is still running.".to_string(),
        ));
    }
    let mut input = parse_input(job.input).map_err(|e| {
        tracing::error!("Unreadable input of bank import {}: {}", job_id, e);
        ApiError::Internal
    })?;
    let settled: HashSet<String> = job
        .result
        .and_then(|r| serde_json::from_value::<BankImportReport>(r).ok())
        .map(|report| report.items)
        .unwrap_or_default()
        .into_iter()
        .filter(|item| item.status != BankImportStatus::Failed)
        .map(|item| item.external_transaction_id)
        .collect();
    input
        .transactions
        .retain(|r| !settled.contains(&r.external_transaction_id));
    input
        .links
        .retain(|l| !settled.contains(&l.external_transaction_id));
    if input.transactions.is_empty() && input.links.is_empty() {
        return Err(ApiError::BadRequest(
            "Every row of this import went through. There is nothing to retry.".to_string(),
        ));
    }
    input.confirmed_writes = confirmed_writes;
    queue(pool, user_id, Some(job_id), input)
}

fn queue(
    pool: &DbPool,
    user_id: Uuid,
    previous_job_id: Option<Uuid>,
    input: BankImportInput,
) -> ApiResult<(BackgroundJob, usize)> {
    let total = input.transactions.len() + input.links.len();
    let input = serde_json::to_value(input).map_err(|e| {
        tracing::error!("Failed to serialize bank import input: {}", e);
        ApiError::Internal
    })?;
    let job = BackgroundJobRepository::create_job(
        pool,
        NewBackgroundJob {
            user_id,
            job_type: JobType::BankImport,
            status: JobStatus::Pending,
            previous_job_id,
            input: Some(input),
        },
    )?;
    tracing::info!(
        "Queued bank import {} with {} row(s) for user {}",
        job.id,
        total,
        user_id
    );
    Ok((job, total))
}

/// The account a finished bank sync read. `None` when there is no readable report, which
/// [`start`] refuses with the reason.
pub fn account_of(pool: &DbPool, user_id: Uuid, sync_job_id: Uuid) -> ApiResult<Option<Uuid>> {
    let job = own_job(pool, user_id, sync_job_id, JobType::BankSync)?;
    Ok(job
        .result
        .and_then(|result| serde_json::from_value::<BankSyncReport>(result).ok())
        .and_then(|report| Uuid::parse_str(&report.account_id).ok()))
}

/// The user's job of this type. Another user's looks the same as a missing one.
fn own_job(
    pool: &DbPool,
    user_id: Uuid,
    job_id: Uuid,
    job_type: JobType,
) -> ApiResult<BackgroundJob> {
    BackgroundJobRepository::find_by_id(pool, job_id)?
        .filter(|job| job.user_id == user_id && job.job_type == job_type)
        .ok_or_else(|| ApiError::NotFound("Job not found".to_string()))
}

fn external_ids<'a>(
    rows: &'a [BankImportRow],
    links: &'a [BankLinkRequest],
) -> impl Iterator<Item = &'a str> {
    rows.iter()
        .map(|r| r.external_transaction_id.as_str())
        .chain(links.iter().map(|l| l.external_transaction_id.as_str()))
}

fn parse_input(input: Option<serde_json::Value>) -> Result<BankImportInput, serde_json::Error> {
    serde_json::from_value(input.unwrap_or_default())
}

// ─── Running (worker) ────────────────────────────────────────────────

/// Run a queued import. `Err` is the text shown on the failed job; what was imported
/// before it stopped stays, and stays listed in the job's result.
pub async fn run_job(
    pool: &DbPool,
    split_sync: Option<&SplitSyncService>,
    job_id: Uuid,
    user_id: Uuid,
    input: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let mut input = parse_input(input).map_err(|e| {
        tracing::error!("Unreadable input of bank import {}: {}", job_id, e);
        "This import could not be read. Open the bank sync and review it again.".to_string()
    })?;

    let guarded = input
        .confirmed_writes
        .take()
        .map(ConfirmedWrites::new)
        .zip(split_sync)
        .map(|(confirmed, service)| {
            service.with_wrapped_providers(|p| GuardedProvider::wrap(p, confirmed.clone()))
        });
    let split_sync = guarded.as_ref().or(split_sync);

    let report = import(pool, split_sync, user_id, input, |report| {
        // Progress is only for looking at, so failing to save it must not stop the import.
        let saved = to_json(report)
            .and_then(|json| BackgroundJobRepository::update_progress(pool, job_id, json));
        if let Err(e) = saved {
            tracing::warn!("Could not save progress of bank import {}: {}", job_id, e);
        }
    })
    .await
    .and_then(|report| to_json(&report));

    report.map_err(|e| {
        tracing::error!("Bank import {} stopped: {}", job_id, e);
        e.reason_or(JOB_FAULT)
    })
}

fn to_json(report: &BankImportReport) -> ApiResult<serde_json::Value> {
    serde_json::to_value(report).map_err(|e| {
        tracing::error!("Failed to serialize bank import report: {}", e);
        ApiError::Internal
    })
}

/// Import everything in `input`, calling `on_progress` before the first batch, after each
/// one and after each split that was sent. A row that can't be saved is reported and the
/// others go on; `Err` means the import could not continue at all.
pub async fn import(
    pool: &DbPool,
    split_sync: Option<&SplitSyncService>,
    user_id: Uuid,
    input: BankImportInput,
    on_progress: impl Fn(&BankImportReport),
) -> ApiResult<BankImportReport> {
    let mut report = BankImportReport {
        summary: BankImportSummary {
            total: input.transactions.len() + input.links.len(),
            ..Default::default()
        },
        items: Vec::new(),
    };
    on_progress(&report);
    // One provider-groups listing for the whole import.
    let split_sync = split_sync.map(SplitSyncService::for_sync_run);

    for links in input.links.chunks(BATCH) {
        for item in import_links(pool, user_id, input.bank_provider_id, links).await? {
            report.add(item, false);
        }
        on_progress(&report);
    }
    for rows in input.transactions.chunks(BATCH) {
        let items = import_rows(pool, user_id, &input, rows).await?;
        let to_sync = match &split_sync {
            Some(_) => {
                let split = items
                    .iter()
                    .zip(rows)
                    .filter(|(_, row)| row.is_split())
                    .filter_map(|(item, _)| item.transaction_id)
                    .collect();
                repositories::transaction::split_with_linked_people(pool, split).await?
            }
            None => Vec::new(),
        };
        for (mut item, row) in items.into_iter().zip(rows) {
            let sent = item.transaction_id.filter(|id| to_sync.contains(id));
            if let (Some(service), Some(id)) = (&split_sync, sent) {
                item.sync_error = sync_split(service, id).await.err();
            }
            report.add(item, row.transfer.is_some());
            if sent.is_some() {
                on_progress(&report);
            }
        }
        on_progress(&report);
    }

    let s = &report.summary;
    tracing::info!(
        "Bank import for user {}: {} created, {} linked, {} already imported, {} failed",
        user_id,
        s.created,
        s.linked,
        s.skipped,
        s.failed
    );
    Ok(report)
}

/// Send one imported split to its provider, as saving a transaction does. The import
/// stands whatever happens here: `Err` is the reason to show, and the sync record keeps it.
async fn sync_split(service: &SplitSyncService, transaction_id: Uuid) -> Result<(), String> {
    match service.sync_after_save(transaction_id).await {
        Ok(result) if result["status"] == "mismatch" => Err(MISMATCH_KEPT.to_string()),
        Ok(_) => Ok(()),
        Err(e) => {
            tracing::warn!(
                "Split of imported transaction {} not synced: {}",
                transaction_id,
                e
            );
            Err(match e {
                ApiError::External(reason) => reason,
                other => other.reason_or(SYNC_FAULT),
            })
        }
    }
}

impl BankImportReport {
    fn add(&mut self, item: BankImportItem, is_transfer: bool) {
        let s = &mut self.summary;
        s.processed += 1;
        match item.status {
            BankImportStatus::Created => {
                s.created += 1;
                s.transfers += usize::from(is_transfer);
            }
            BankImportStatus::Linked => s.linked += 1,
            BankImportStatus::Skipped => s.skipped += 1,
            BankImportStatus::Failed => s.failed += 1,
        }
        self.items.push(item);
    }
}

async fn write(
    pool: &DbPool,
    user_id: Uuid,
    bank_provider_id: Uuid,
    links: Vec<LinkExistingRow>,
    rows: Vec<LinkedImportRow>,
) -> ApiResult<ImportOutcomes> {
    repositories::bank_sync::import_linked(
        pool,
        user_id,
        bank_provider_id,
        links,
        rows,
        RowFailure::SkipRow,
    )
    .await?
    .ok_or_else(|| ApiError::NotFound("The bank connection was removed.".to_string()))
}

async fn import_links(
    pool: &DbPool,
    user_id: Uuid,
    bank_provider_id: Uuid,
    links: &[BankLinkRequest],
) -> ApiResult<Vec<BankImportItem>> {
    let targets = links
        .iter()
        .map(|l| LinkExistingRow {
            external_id: l.external_transaction_id.clone(),
            transaction_id: l.transaction_id,
        })
        .collect();
    let outcomes = write(pool, user_id, bank_provider_id, targets, Vec::new()).await?;
    let described = repositories::bank_sync::describe_transactions(
        pool,
        user_id,
        links.iter().map(|l| l.transaction_id).collect(),
    )
    .await?;

    Ok(links
        .iter()
        .zip(outcomes.links)
        .map(|(link, outcome)| {
            let (title, amount, date) = match described.get(&link.transaction_id).cloned() {
                Some((title, amount, date)) => {
                    (Some(title), Some(money_string(&amount)), Some(date))
                }
                None => (None, None, None),
            };
            let (status, error) = match outcome {
                Ok(()) => (BankImportStatus::Linked, None),
                Err(LinkRefusal::AlreadyImported) => (BankImportStatus::Skipped, None),
                Err(refusal) => (
                    BankImportStatus::Failed,
                    Some(refusal.message().to_string()),
                ),
            };
            BankImportItem {
                external_transaction_id: link.external_transaction_id.clone(),
                transaction_id: (status == BankImportStatus::Linked).then_some(link.transaction_id),
                status,
                title,
                amount,
                date,
                error,
                sync_error: None,
            }
        })
        .collect())
}

/// Create one batch. The items are parallel to `rows`.
async fn import_rows(
    pool: &DbPool,
    user_id: Uuid,
    input: &BankImportInput,
    rows: &[BankImportRow],
) -> ApiResult<Vec<BankImportItem>> {
    let mut items: Vec<Option<BankImportItem>> = Vec::new();
    let checked =
        match transaction_service::check_bank_rows(pool, user_id, input.account_id, rows).await {
            Ok(checked) => {
                items.resize_with(rows.len(), || None);
                checked
            }
            // Something changed since the review, such as a deleted category. Check the
            // rows one by one, so only those it concerns fail.
            Err(_) => {
                let mut checked = Vec::new();
                for row in rows {
                    let one = std::slice::from_ref(row);
                    match transaction_service::check_bank_rows(pool, user_id, input.account_id, one)
                        .await
                    {
                        Ok(mut ok) => {
                            checked.append(&mut ok);
                            items.push(None);
                        }
                        Err(e) => items.push(Some(failed(row, &e))),
                    }
                }
                checked
            }
        };

    let outcomes = write(pool, user_id, input.bank_provider_id, Vec::new(), checked).await?;
    let mut outcomes = outcomes.rows.into_iter();
    Ok(items
        .into_iter()
        .zip(rows)
        .map(|(item, row)| {
            item.unwrap_or_else(|| match outcomes.next() {
                Some(LinkedImportOutcome::Created(t)) => created(row, t),
                Some(LinkedImportOutcome::AlreadyImported) => {
                    row_item(row, BankImportStatus::Skipped)
                }
                Some(LinkedImportOutcome::Failed(e)) => failed(row, &e),
                // import_linked answers for every row it is given.
                None => failed(row, &ApiError::Internal),
            })
        })
        .collect())
}

fn row_item(row: &BankImportRow, status: BankImportStatus) -> BankImportItem {
    BankImportItem {
        external_transaction_id: row.external_transaction_id.clone(),
        status,
        title: Some(row.title.clone()),
        amount: Some(money_string(&row.amount)),
        date: Some(row.date),
        transaction_id: None,
        error: None,
        sync_error: None,
    }
}

fn created(row: &BankImportRow, created: CreatedRow) -> BankImportItem {
    BankImportItem {
        transaction_id: Some(created.transaction.id),
        ..row_item(row, BankImportStatus::Created)
    }
}

fn failed(row: &BankImportRow, error: &ApiError) -> BankImportItem {
    let reason = match error {
        // Gone before the check, or between the check and the write.
        ApiError::Database(
            diesel::result::Error::NotFound
            | diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::ForeignKeyViolation,
                _,
            ),
        ) if row.is_split() => {
            "Its category, or someone it is split with, no longer exists.".to_string()
        }
        ApiError::Database(
            diesel::result::Error::NotFound
            | diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::ForeignKeyViolation,
                _,
            ),
        ) => "Its category or the other account no longer exists.".to_string(),
        other => other.reason_or(ROW_FAULT),
    };
    // Batch errors start with the row's title, which the item already shows.
    let reason = reason
        .strip_prefix(&format!("{}: ", row.title))
        .map(str::to_string)
        .unwrap_or(reason);
    BankImportItem {
        error: Some(reason),
        ..row_item(row, BankImportStatus::Failed)
    }
}
