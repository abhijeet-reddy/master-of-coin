//! Ignoring drift items (#41).
//!
//! A stored drift report is never rewritten. What the user ignores is kept on its own and
//! applied each time a report is read, by [`mark_ignored`]. Every endpoint that returns a
//! drift job goes through it, so the report, the job list and a schedule's recent jobs
//! always agree.
//!
//! An ignore covers the difference the user looked at. When an amount, a currency or a share
//! changes on either side, the item is reported again.

use std::collections::HashMap;
use std::str::FromStr;

use bigdecimal::BigDecimal;
use uuid::Uuid;

use crate::DbPool;
use crate::errors::ApiError;
use crate::models::Transaction;
use crate::models::background_job::BackgroundJob;
use crate::models::drift_detection::{
    DriftItemRef, DriftReport, DriftedItem, ExternalSplitInfo, IgnoredDriftItem, LocalSplitInfo,
    MissingOnExternal, MissingOnLocal, NewIgnoredDriftItem,
};
use crate::repositories::{self, ignored_drift};
use crate::services::drift_detection_service::drift_of;
use crate::services::split_provider::ExternalExpenseDetail;
use crate::types::{JobStatus, JobType, SplitProviderType};

/// Which item of a report an ignore is about: the transaction, the expense, or both when
/// they are linked and differ.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ItemKey {
    transaction_id: Option<Uuid>,
    /// Set for an expense, and for a transaction missing on one of its providers.
    provider_type: Option<SplitProviderType>,
    external_expense_id: Option<String>,
}

/// An item of a report as this service sees it.
trait ReportItem {
    fn key(&self) -> ItemKey;
    /// The amounts and shares behind the item, in a form that only changes when they do.
    fn difference(&self) -> String;
    fn title(&self) -> &str;
}

impl ReportItem for DriftedItem {
    fn key(&self) -> ItemKey {
        ItemKey {
            transaction_id: Some(self.transaction_id),
            provider_type: Some(self.provider_type),
            external_expense_id: Some(self.external_expense_id.clone()),
        }
    }
    fn difference(&self) -> String {
        let mut difference = format!(
            "here {} [{}] provider {} [{}]",
            money(&self.local_amount),
            local_shares(&self.local_splits),
            money(&self.external_cost),
            external_shares(&self.external_splits)
        );
        if let Some(total) = &self.local_total {
            difference += &format!(" of {}", money(total));
        }
        // Named only when it is part of the difference, so other ignores keep their text.
        if let (Some(here), Some(there)) = (&self.local_currency, &self.external_currency)
            && here != there
        {
            difference += &format!(" {here} and {there}");
        }
        difference
    }
    fn title(&self) -> &str {
        &self.transaction_title
    }
}

impl ReportItem for MissingOnExternal {
    fn key(&self) -> ItemKey {
        ItemKey {
            transaction_id: Some(self.transaction_id),
            provider_type: self.provider_type,
            external_expense_id: None,
        }
    }
    fn difference(&self) -> String {
        format!(
            "here {} [{}]",
            money(&self.amount),
            local_shares(&self.splits)
        )
    }
    fn title(&self) -> &str {
        &self.transaction_title
    }
}

impl ReportItem for MissingOnLocal {
    fn key(&self) -> ItemKey {
        ItemKey {
            transaction_id: None,
            provider_type: Some(self.provider_type),
            external_expense_id: Some(self.external_expense_id.clone()),
        }
    }
    fn difference(&self) -> String {
        format!(
            "provider {} {} [{}]",
            money(&self.cost),
            self.currency_code,
            external_shares(&self.users)
        )
    }
    fn title(&self) -> &str {
        &self.description
    }
}

/// Providers write the same amount as "50", "50.0" or "50.00".
fn money(amount: &str) -> String {
    BigDecimal::from_str(amount.trim())
        .map(|value| format!("{value:.2}"))
        .unwrap_or_else(|_| amount.trim().to_string())
}

/// Neither side promises an order.
fn sorted(mut shares: Vec<String>) -> String {
    shares.sort();
    shares.join(", ")
}

fn local_shares(splits: &[LocalSplitInfo]) -> String {
    sorted(
        splits
            .iter()
            .map(|s| {
                let owes = format!("{} owes {}", s.external_user_id, money(&s.owed_share));
                match s.paid_share.as_deref().map(money) {
                    Some(paid) if paid != "0.00" => format!("{owes} paid {paid}"),
                    _ => owes,
                }
            })
            .collect(),
    )
}

fn external_shares(users: &[ExternalSplitInfo]) -> String {
    sorted(
        users
            .iter()
            .map(|u| {
                format!(
                    "{} owes {} paid {}",
                    u.external_user_id,
                    money(&u.owed_share),
                    money(&u.paid_share)
                )
            })
            .collect(),
    )
}

/// Everything a user ignores, by item.
struct Ignored(HashMap<ItemKey, String>);

impl Ignored {
    fn new(rows: Vec<IgnoredDriftItem>) -> Self {
        Self(
            rows.into_iter()
                .map(|row| {
                    let key = ItemKey {
                        transaction_id: row.transaction_id,
                        provider_type: row.provider_type,
                        external_expense_id: row.external_expense_id,
                    };
                    (key, row.difference)
                })
                .collect(),
        )
    }

    fn covers(&self, item: &impl ReportItem) -> bool {
        self.0
            .get(&item.key())
            .is_some_and(|difference| *difference == item.difference())
    }

    /// Flag the ignored items of a report and leave them out of its counts.
    fn apply(&self, report: &mut DriftReport) {
        for item in &mut report.drifted {
            item.ignored = self.covers(item);
        }
        for item in &mut report.missing_on_external {
            item.ignored = self.covers(item);
        }
        for item in &mut report.missing_on_local {
            item.ignored = self.covers(item);
        }
        let summary = &mut report.summary;
        summary.drifted = open(report.drifted.iter().map(|i| i.ignored));
        summary.missing_on_external = open(report.missing_on_external.iter().map(|i| i.ignored));
        summary.missing_on_local = open(report.missing_on_local.iter().map(|i| i.ignored));
        let listed =
            report.drifted.len() + report.missing_on_external.len() + report.missing_on_local.len();
        summary.ignored = listed as i64
            - summary.drifted
            - summary.missing_on_external
            - summary.missing_on_local;
    }
}

fn open(ignored: impl Iterator<Item = bool>) -> i64 {
    ignored.filter(|ignored| !ignored).count() as i64
}

/// The report of a finished drift check, if this job is one.
pub fn report_of(job: &BackgroundJob) -> Result<Option<DriftReport>, ApiError> {
    if job.job_type != JobType::DriftDetection || job.status != JobStatus::Completed {
        return Ok(None);
    }
    job.result
        .as_ref()
        .map(|result| {
            serde_json::from_value(result.clone()).map_err(|e| {
                tracing::error!("Failed to read the drift report of job {}: {}", job.id, e);
                ApiError::Internal
            })
        })
        .transpose()
}

/// Apply what the user ignores to the drift reports among these jobs. All of them are the
/// user's. Other jobs, and unfinished checks, are left alone.
pub async fn mark_ignored(
    pool: &DbPool,
    user_id: Uuid,
    jobs: &mut [BackgroundJob],
) -> Result<(), ApiError> {
    if !jobs.iter().any(|j| j.job_type == JobType::DriftDetection) {
        return Ok(());
    }
    let ignored = Ignored::new(ignored_drift::list_by_user(pool, user_id).await?);
    if ignored.0.is_empty() {
        return Ok(());
    }
    for job in jobs {
        if let Some(mut report) = report_of(job)? {
            ignored.apply(&mut report);
            job.result = Some(serde_json::to_value(&report).map_err(|e| {
                tracing::error!("Failed to write the drift report of job {}: {}", job.id, e);
                ApiError::Internal
            })?);
        }
    }
    Ok(())
}

/// Ignore items of a report, or stop ignoring them. All of them or, on an error, none.
pub async fn set_ignored(
    pool: &DbPool,
    user_id: Uuid,
    report: &DriftReport,
    items: &[DriftItemRef],
    ignored: bool,
) -> Result<(), ApiError> {
    // By item, so one that is named twice is written once.
    let mut rows: HashMap<ItemKey, (NewIgnoredDriftItem, String)> = HashMap::new();
    for item in items {
        let (key, difference, title) = find(report, item)?;
        let row = NewIgnoredDriftItem {
            user_id,
            transaction_id: key.transaction_id,
            provider_type: key.provider_type,
            external_expense_id: key.external_expense_id.clone(),
            difference,
        };
        rows.insert(key, (row, title));
    }
    let (rows, titles): (Vec<_>, Vec<_>) = rows.into_values().unzip();

    repositories::in_transaction(pool, "set_ignored_drift_items", move |conn| {
        if !ignored {
            return ignored_drift::delete_conn(conn, &rows);
        }
        // The report can be older than the deletion of one of its transactions.
        let ids: Vec<Uuid> = rows.iter().filter_map(|r| r.transaction_id).collect();
        let existing = ignored_drift::existing_transactions_conn(conn, user_id, &ids)?;
        let gone = rows
            .iter()
            .zip(&titles)
            .find(|(row, _)| row.transaction_id.is_some_and(|id| !existing.contains(&id)));
        if let Some((_, title)) = gone {
            return Err(ApiError::Validation(format!(
                "\"{title}\" has been deleted, so there is nothing left to ignore"
            )));
        }
        ignored_drift::upsert_conn(conn, &rows)
    })
    .await
}

/// Leave the difference between a transaction and the expense the user linked it to, until
/// an amount or a share changes on either side (#365). Nothing to do when they agree.
pub async fn accept(
    pool: &DbPool,
    transaction: &Transaction,
    expense: &ExternalExpenseDetail,
    owner_id: &str,
) -> Result<(), ApiError> {
    let Some(item) = drift_of(pool, transaction, expense, owner_id)? else {
        return Ok(());
    };
    let key = item.key();
    let row = NewIgnoredDriftItem {
        user_id: transaction.user_id,
        transaction_id: key.transaction_id,
        provider_type: key.provider_type,
        external_expense_id: key.external_expense_id.clone(),
        difference: item.difference(),
    };
    repositories::in_transaction(pool, "accept_difference", move |conn| {
        ignored_drift::upsert_conn(conn, &[row])
    })
    .await
}

/// Whether the user leaves this pair as it is, and neither side has changed since.
pub async fn is_accepted(
    pool: &DbPool,
    transaction: &Transaction,
    expense: &ExternalExpenseDetail,
    owner_id: &str,
) -> Result<bool, ApiError> {
    let mut rows = ignored_drift::list_by_user(pool, transaction.user_id).await?;
    rows.retain(|row| row.transaction_id == Some(transaction.id));
    if rows.is_empty() {
        return Ok(false);
    }
    let item = drift_of(pool, transaction, expense, owner_id)?;
    Ok(item.is_some_and(|item| Ignored::new(rows).covers(&item)))
}

/// The item of the report that a request names.
fn find(
    report: &DriftReport,
    wanted: &DriftItemRef,
) -> Result<(ItemKey, String, String), ApiError> {
    fn found(item: &impl ReportItem) -> (ItemKey, String, String) {
        (item.key(), item.difference(), item.title().to_string())
    }
    let hit = match (
        wanted.transaction_id,
        &wanted.external_expense_id,
        &wanted.provider_type,
    ) {
        (Some(id), None, provider) => {
            let drifted = report
                .drifted
                .iter()
                .filter(|i| i.transaction_id == id)
                .map(found);
            let missing = report
                .missing_on_external
                .iter()
                .filter(|i| i.transaction_id == id)
                .map(found);
            let mut hits = drifted
                .chain(missing)
                .filter(|(key, _, _)| provider.is_none() || key.provider_type == *provider);
            let hit = hits.next();
            if hits.next().is_some() {
                return Err(ApiError::Validation(
                    "This transaction is split across providers, so name the provider_type too"
                        .to_string(),
                ));
            }
            hit
        }
        (None, Some(expense), Some(provider)) => report
            .missing_on_local
            .iter()
            .find(|i| i.external_expense_id == *expense && i.provider_type == *provider)
            .map(found),
        _ => {
            return Err(ApiError::Validation(
                "Name each item by its transaction_id, with its provider_type when it is \
                 split across providers, or by its external_expense_id and provider_type when \
                 it is missing locally"
                    .to_string(),
            ));
        }
    };
    hit.ok_or_else(|| {
        ApiError::Validation("One of these items is not in this drift report".to_string())
    })
}
