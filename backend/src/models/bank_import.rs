//! Bank imports that run as a background job (#57).

use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    BankLinkRequest, CreateTransactionRequest, transaction::TransactionSplitInput,
    transfer::ConvertToTransferRequest,
};
use crate::types::JobStatus;

/// Body of `POST /bank-providers/sync/:job_id/imports`: the reviewed rows of a bank sync.
///
/// The account and the bank connection are the sync job's.
#[derive(Debug, Deserialize)]
pub struct BankImportRequest {
    /// Bank transactions to create a transaction for.
    #[serde(default)]
    pub transactions: Vec<BankImportRow>,
    /// Bank transactions the user already has a transaction for.
    #[serde(default)]
    pub links: Vec<BankLinkRequest>,
}

/// One bank transaction as the user edited it in the review.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BankImportRow {
    pub external_transaction_id: String,
    pub title: String,
    #[serde(deserialize_with = "crate::utils::decimal::deserialize_money")]
    pub amount: BigDecimal,
    pub date: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// The other side, when the row is one side of a transfer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer: Option<ConvertToTransferRequest>,
    /// The people it is split with, under the same rules as on `POST /transactions` (#367).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub splits: Option<Vec<TransactionSplitInput>>,
    /// The saved group the split was made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_group_id: Option<Uuid>,
    /// What to do with its split on each provider (#365).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub split_links: Vec<super::split_link::SplitLinkInput>,
}

impl BankImportRow {
    pub fn is_split(&self) -> bool {
        self.splits.as_ref().is_some_and(|s| !s.is_empty())
    }

    pub fn to_request(&self, account_id: Uuid) -> CreateTransactionRequest {
        CreateTransactionRequest {
            parts: None,
            payment: None,
            account_id,
            category_id: self.category_id,
            title: self.title.clone(),
            amount: self.amount.clone(),
            date: self.date,
            notes: self.notes.clone(),
            splits: self.splits.clone(),
            skip_split_sync: false,
            split_group_id: self.split_group_id,
            split_links: self.split_links.clone(),
        }
    }
}

/// What a `BANK_IMPORT` job stores in `background_jobs.input`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BankImportInput {
    pub bank_provider_id: Uuid,
    pub account_id: Uuid,
    /// The bank sync whose rows were reviewed.
    pub sync_job_id: Uuid,
    pub transactions: Vec<BankImportRow>,
    pub links: Vec<BankLinkRequest>,
    /// The external writes the user confirmed when starting the job (#114). The worker
    /// sends nothing else. Absent for API callers, who are not asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_writes: Option<Vec<String>>,
}

/// What a `BANK_IMPORT` job stores in `background_jobs.result`, while it runs too.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BankImportReport {
    pub summary: BankImportSummary,
    /// The rows handled so far: links first, then created rows.
    pub items: Vec<BankImportItem>,
}

/// `processed` is `created + linked + skipped + failed`, and reaches `total` at the end.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BankImportSummary {
    pub total: usize,
    pub processed: usize,
    pub created: usize,
    /// How many of the created rows are one side of a transfer.
    pub transfers: usize,
    pub linked: usize,
    pub skipped: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BankImportStatus {
    Created,
    Linked,
    /// Already imported before; nothing was done.
    Skipped,
    /// Nothing was saved for this row; `error` says why.
    Failed,
}

/// What happened to one bank transaction.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BankImportItem {
    pub external_transaction_id: String,
    pub status: BankImportStatus,
    /// Absent when a link names a transaction that is not there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<DateTime<Utc>>,
    /// The transaction created or linked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transaction_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The row was imported, but its split did not reach the split provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_error: Option<String>,
}

/// Response of the routes that queue an import (202 Accepted).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartBankImportResponse {
    pub job_id: Uuid,
    pub status: JobStatus,
    /// How many bank transactions the job handles.
    pub total_items: usize,
}
