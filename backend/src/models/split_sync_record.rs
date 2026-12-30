use chrono::{DateTime, Utc};
use diesel::{Identifiable, Insertable, Queryable, Selectable};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::schema::split_sync_records;

/// Sync status enum
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SyncStatus {
    Pending,
    Synced,
    Failed,
    Deleted,
}

impl SyncStatus {
    pub fn as_str(&self) -> &str {
        match self {
            SyncStatus::Pending => "pending",
            SyncStatus::Synced => "synced",
            SyncStatus::Failed => "failed",
            SyncStatus::Deleted => "deleted",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(SyncStatus::Pending),
            "synced" => Some(SyncStatus::Synced),
            "failed" => Some(SyncStatus::Failed),
            "deleted" => Some(SyncStatus::Deleted),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Queryable, Selectable, Identifiable)]
#[diesel(table_name = split_sync_records)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct SplitSyncRecord {
    pub id: Uuid,
    /// The split row this record tracks. `None` only on a RELEASED record: one detached
    /// from its split when the transaction stopped being split, kept until the remote
    /// expense is deleted (#109). See `released_transaction_id`.
    pub transaction_split_id: Option<Uuid>,
    pub split_provider_id: Uuid,
    pub external_expense_id: Option<String>,
    pub sync_status: String,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub retry_count: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Set on a released record: the transaction whose un-split released the remote
    /// expense this record still points at. The record lives until the provider-side
    /// delete succeeds, and a failed delete leaves it `failed` with the reason.
    pub released_transaction_id: Option<Uuid>,
    /// The provider group the expense was last pushed into. `None` when it was pushed
    /// with no group, or before this was recorded. Clearing a transaction's split group
    /// only moves the expense out of a group MOC itself put it in (#111).
    pub external_group_id: Option<String>,
    /// A create was sent for this record and its outcome is unknown (a timeout, or an
    /// error after the provider saved it), so the provider may hold an expense that
    /// `external_expense_id` does not name. Only meaningful while that id is `None` (#240).
    pub create_unconfirmed: bool,
    /// The request of that create (a `CreateExternalExpense`), because an edit changes the
    /// transaction but not the expense it left behind (#261). `None` on records from before
    /// this was stored.
    pub unconfirmed_create: Option<serde_json::Value>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = split_sync_records)]
pub struct NewSplitSyncRecord {
    pub transaction_split_id: Uuid,
    pub split_provider_id: Uuid,
    pub external_expense_id: Option<String>,
    pub sync_status: String,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub retry_count: i32,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSplitSyncRecord {
    pub external_expense_id: Option<String>,
    pub sync_status: Option<String>,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub retry_count: Option<i32>,
}

// Response DTOs
#[derive(Debug, Serialize, Deserialize)]
pub struct SplitSyncStatusResponse {
    pub id: Uuid,
    /// `None` only for a released record (see `SplitSyncRecord::transaction_split_id`).
    pub transaction_split_id: Option<Uuid>,
    pub split_provider_id: Uuid,
    pub provider_type: crate::types::SplitProviderType, // Included for convenience
    pub external_expense_id: Option<String>,
    pub sync_status: SyncStatus,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub retry_count: i32,
    pub external_url: Option<String>, // Constructed based on provider
}

impl SplitSyncRecord {
    pub fn status(&self) -> SyncStatus {
        SyncStatus::from_str(&self.sync_status).unwrap_or(SyncStatus::Pending)
    }
}

/// Request body for resolving a split mismatch
#[derive(Debug, serde::Deserialize)]
pub struct ResolveMismatchRequest {
    pub external_expense_id: String,
    /// "push" to overwrite provider with local data, "pull" to update local transaction from provider
    pub action: String,
}

/// Request body for importing an external expense as a "paid by others" transaction
#[derive(Debug, serde::Deserialize)]
pub struct SyncExternalExpenseRequest {
    /// The external expense ID on the split provider (e.g., Splitwise expense ID)
    pub external_expense_id: String,
}
