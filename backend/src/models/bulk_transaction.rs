//! Bulk transaction operations models

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{CreateTransactionRequest, TransactionResponse, transfer::ConvertToTransferRequest};

/// Request for bulk create transactions
#[derive(Debug, Deserialize)]
pub struct BulkCreateRequest {
    pub account_id: Uuid,
    pub transactions: Vec<BulkCreateRow>,
    /// Optional bank sync metadata for creating bank_sync_records alongside transactions.
    /// When present, each created transaction is linked to its external bank transaction ID.
    #[serde(default)]
    pub bank_sync_metadata: Option<BankSyncMetadata>,
}

/// One transaction to create, optionally as one side of a transfer.
#[derive(Debug, Deserialize)]
pub struct BulkCreateRow {
    #[serde(flatten)]
    pub transaction: CreateTransactionRequest,
    /// The other side, with the same fields and rules as convert-to-transfer. A row
    /// can't have both this and `splits`.
    #[serde(default)]
    pub transfer: Option<ConvertToTransferRequest>,
}

impl From<CreateTransactionRequest> for BulkCreateRow {
    fn from(transaction: CreateTransactionRequest) -> Self {
        Self {
            transaction,
            transfer: None,
        }
    }
}

/// Bank sync metadata to link imported transactions to their external bank IDs.
///
/// The `external_transaction_ids` array must be parallel to the `transactions` array
/// in `BulkCreateRequest` — i.e. `external_transaction_ids[i]` corresponds to
/// `transactions[i]`.
#[derive(Debug, Deserialize)]
pub struct BankSyncMetadata {
    /// The bank provider that sourced these transactions
    pub bank_provider_id: Uuid,
    /// External transaction IDs from the bank, parallel to the transactions array
    pub external_transaction_ids: Vec<String>,
    /// Bank transactions the user matched to transactions they already have.
    /// Linking creates nothing and leaves the transaction as it is.
    #[serde(default)]
    pub links: Vec<BankLinkRequest>,
}

/// Link one bank transaction to an existing transaction on the same account.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BankLinkRequest {
    pub external_transaction_id: String,
    pub transaction_id: Uuid,
}

/// Response from bulk create endpoint
#[derive(Debug, Serialize, Deserialize)]
pub struct BulkCreateResponse {
    pub success: bool,
    pub data: BulkCreateData,
}

/// Data payload for bulk create response
#[derive(Debug, Serialize, Deserialize)]
pub struct BulkCreateData {
    /// Number of rows created. A counterpart created for a transfer is not a row.
    pub created: usize,
    /// How many of the created rows are one side of a transfer
    #[serde(default)]
    pub transfers: usize,
    /// Number of failed transactions
    pub failed: usize,
    /// Successfully created transactions
    pub transactions: Vec<TransactionResponse>,
    /// Errors for failed transactions
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errors: Option<Vec<BulkCreateError>>,
    /// Bank transactions linked to an existing transaction
    pub linked: usize,
    /// Links that were refused; nothing was changed for these
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub link_errors: Vec<BankLinkError>,
    /// The background job that sends the imported splits to the split providers (#367)
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub split_sync_job_id: Option<Uuid>,
}

/// Why one requested bank link was refused
#[derive(Debug, Serialize, Deserialize)]
pub struct BankLinkError {
    pub external_transaction_id: String,
    /// Error message
    pub error: String,
}

/// Error information for a failed transaction in bulk create
#[derive(Debug, Serialize, Deserialize)]
pub struct BulkCreateError {
    /// Index of the transaction in the request array
    pub index: usize,
    /// Error message
    pub error: String,
}
