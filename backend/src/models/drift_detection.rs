use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use diesel::{Insertable, Queryable, Selectable};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::schema::ignored_drift_items;
use crate::services::split_comparison::DebtDetails;
use crate::types::{CurrencyCode, JobStatus, SplitProviderType};

/// Request body for POST /api/v1/drift-detection
#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
pub struct DriftDetectionRequest {
    pub start_date: DateTime<Utc>,
    pub end_date: DateTime<Utc>,
}

/// Request body for PUT /api/v1/drift-detection/:job_id/ignored
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetIgnoredRequest {
    /// true to ignore the items, false to stop ignoring them
    pub ignored: bool,
    pub items: Vec<DriftItemRef>,
}

/// Names one item of a drift report: by its transaction, or by its expense when the item is
/// missing locally. A transaction split across providers can have an item for each, so there
/// the provider is needed too.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DriftItemRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transaction_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_expense_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_type: Option<SplitProviderType>,
}

/// A drift item the user chose to leave as it is.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = ignored_drift_items)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct IgnoredDriftItem {
    pub transaction_id: Option<Uuid>,
    pub provider_type: Option<SplitProviderType>,
    pub external_expense_id: Option<String>,
    pub difference: String,
}

#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = ignored_drift_items)]
pub struct NewIgnoredDriftItem {
    pub user_id: Uuid,
    pub transaction_id: Option<Uuid>,
    pub provider_type: Option<SplitProviderType>,
    pub external_expense_id: Option<String>,
    pub difference: String,
}

/// Response for POST /api/v1/drift-detection (202 Accepted)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartJobResponse {
    pub job_id: Uuid,
    pub status: JobStatus,
    pub message: String,
}

/// Response for GET /api/v1/drift-detection/:job_id
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftDetectionJobResponse {
    pub job_id: Uuid,
    pub status: JobStatus,
    pub created_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<DriftReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The full drift report stored as JSONB in background_jobs.result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftReport {
    pub summary: DriftSummary,
    pub drifted: Vec<DriftedItem>,
    pub missing_on_external: Vec<MissingOnExternal>,
    pub missing_on_local: Vec<MissingOnLocal>,
}

/// Summary counts for the drift report. A transaction split across providers counts once for
/// each, on both sides, because each provider holds its own expense for it. `drifted` and the `missing_*` counts leave ignored
/// items out; the totals include them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftSummary {
    pub total_local: i64,
    pub total_external: i64,
    pub synced: i64,
    pub drifted: i64,
    pub missing_on_external: i64,
    pub missing_on_local: i64,
    #[serde(default)]
    pub ignored: i64,
}

/// A linked pair where local and external splits differ
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriftedItem {
    pub transaction_id: Uuid,
    pub transaction_title: String,
    pub transaction_date: DateTime<Utc>,
    pub local_amount: String,
    /// The cost of the whole expense, when it is not `local_amount`: someone else paid it and
    /// that is only the user's share, or only part of a payment was a repayment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_total: Option<String>,
    /// The account's currency. `None` in reports from before it was compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_currency: Option<String>,
    pub external_expense_id: String,
    pub external_description: String,
    pub external_cost: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_currency: Option<String>,
    pub external_date: String,
    pub local_splits: Vec<LocalSplitInfo>,
    /// The user's own share here, under their id on the provider. `None` in reports from
    /// before it was shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_share: Option<OwnShare>,
    pub external_splits: Vec<ExternalSplitInfo>,
    /// Provider that owns the external expense (e.g. "splitwise", "splitpro")
    #[serde(default)]
    pub provider_type: SplitProviderType,
    /// The user chose to leave this difference as it is. Set when a report is read.
    #[serde(default)]
    pub ignored: bool,
}

/// A local transaction with splits that has no linked external expense
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingOnExternal {
    pub transaction_id: Uuid,
    pub transaction_title: String,
    pub transaction_date: DateTime<Utc>,
    pub amount: String,
    /// The people of the provider it is missing on
    pub splits: Vec<LocalSplitInfo>,
    /// The provider it is missing on, when the transaction is split across several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_type: Option<SplitProviderType>,
    /// The user chose to leave this difference as it is. Set when a report is read.
    #[serde(default)]
    pub ignored: bool,
}

/// An external expense with no linked local transaction
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingOnLocal {
    pub external_expense_id: String,
    pub description: String,
    pub cost: String,
    pub currency_code: String,
    pub date: String,
    pub users: Vec<ExternalSplitInfo>,
    /// Which of `users` is the user. `None` in reports from before it was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_external_user_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[serde(default)]
    pub unmapped_users: Vec<UnmappedUser>,
    /// Provider that owns the external expense (e.g. "splitwise", "splitpro")
    #[serde(default)]
    pub provider_type: SplitProviderType,
    /// The user chose to leave this difference as it is. Set when a report is read.
    #[serde(default)]
    pub ignored: bool,
}

/// What a person paid and owes on this side, in the same terms as [`ExternalSplitInfo`]: in
/// an expense they owe their share, in a repayment they paid it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalSplitInfo {
    pub person_name: String,
    pub external_user_id: String,
    pub owed_share: String,
    /// `None` in reports from before the direction was compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_share: Option<String>,
}

/// What the user paid and owes on this side. It follows from the amount and the splits, so
/// it is not part of what an ignore remembers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnShare {
    pub external_user_id: String,
    pub owed_share: String,
    pub paid_share: String,
}

/// Split info from the external side (Splitwise user details)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalSplitInfo {
    pub external_user_id: String,
    pub first_name: String,
    pub last_name: String,
    pub owed_share: String,
    pub paid_share: String,
}

/// An external user who has no local person_split_config mapping
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnmappedUser {
    pub external_user_id: String,
    pub first_name: String,
    pub last_name: String,
}

/// Result of fetching local split transactions, grouped by transaction_id.
///
/// Used by the drift detection service's `classify()` function.
/// Made `pub` for integration testing.
#[derive(Debug, Clone)]
pub struct LocalTransactionGroup {
    pub transaction_id: Uuid,
    pub transaction_title: String,
    pub transaction_amount: BigDecimal,
    pub transaction_date: DateTime<Utc>,
    /// The account's currency
    pub currency: CurrencyCode,
    /// Set for a transaction on a debt account ("paid by others")
    pub debt: Option<DebtDetails>,
    pub is_payment: bool,
    pub splits: Vec<LocalSplitRow>,
}

/// A single row from the local split transaction query.
///
/// Used by the drift detection service's `classify()` function.
/// Made `pub` for integration testing.
#[derive(Debug, Clone)]
pub struct LocalSplitRow {
    pub _split_id: Uuid,
    pub person_name: String,
    pub split_amount: BigDecimal,
    pub external_user_id: String,
    pub provider_type: SplitProviderType,
    pub external_expense_id: Option<String>,
    pub _sync_status: Option<String>,
}
