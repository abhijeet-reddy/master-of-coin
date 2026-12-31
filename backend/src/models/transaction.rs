use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use diesel::{Identifiable, Insertable, Queryable, Selectable};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use super::payment::PaymentInfo;
use super::transaction_part::{MatchedParts, TransactionPartInput, TransactionPartResponse};
use super::transaction_split::{self, TransactionSplitResponse};
use crate::schema::transactions;

#[derive(Debug, Clone, Serialize, Deserialize, Queryable, Selectable, Identifiable)]
#[diesel(table_name = transactions)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct Transaction {
    pub id: Uuid,
    pub user_id: Uuid,
    pub account_id: Uuid,
    pub category_id: Option<Uuid>,
    pub title: String,
    pub amount: BigDecimal,
    pub date: DateTime<Utc>,
    pub notes: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub is_deleted: bool,
    pub deleted_at: Option<DateTime<Utc>>,
    /// The split group this transaction was split by, when it was.
    ///
    /// NULL for every free-form split and for every transaction that predates the
    /// feature, which is what keeps the existing behaviour untouched. Must stay LAST
    /// to match the column order in `schema.rs`: Diesel maps `Queryable` by position.
    pub split_group_id: Option<Uuid>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = transactions)]
pub struct NewTransaction {
    pub user_id: Uuid,
    pub account_id: Uuid,
    pub category_id: Option<Uuid>,
    pub title: String,
    pub amount: BigDecimal,
    pub date: DateTime<Utc>,
    pub notes: Option<String>,
    /// `None` for every construction site that has nothing to do with splitting.
    /// Adding this field deliberately breaks all of them at compile time rather than
    /// letting any of them quietly default.
    pub split_group_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
pub struct CreateTransaction {
    pub account_id: Uuid,
    pub category_id: Option<Uuid>,
    pub title: String,
    pub amount: BigDecimal,
    pub date: DateTime<Utc>,
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTransaction {
    pub account_id: Option<Uuid>,
    /// `None` = leave it alone, `Some(None)` = remove it, `Some(Some(id))` = set it.
    pub category_id: Option<Option<Uuid>>,
    pub title: Option<String>,
    pub amount: Option<BigDecimal>,
    pub date: Option<DateTime<Utc>>,
    pub notes: Option<String>,
    /// `None` = leave the column alone, `Some(None)` = set it to NULL,
    /// `Some(Some(id))` = set it.
    ///
    /// Apart from `category_id`, every other field here is a plain `Option` and
    /// therefore CANNOT be set to NULL: the repository applies each one under
    /// `if let Some(..)`, so a JSON `null` is indistinguishable from an omitted field
    /// and becomes a no-op. (Notes are emptied with `""`, which also empties them on
    /// the split provider.)
    pub split_group_id: Option<Option<Uuid>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TransactionType {
    Income,
    Expense,
    Transfer,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate)]
pub struct TransactionSplitInput {
    pub person_id: Uuid,
    /// Amount must be positive and non-zero
    #[validate(custom(function = "crate::models::transaction_split::validate_positive_decimal"))]
    #[serde(deserialize_with = "crate::utils::decimal::deserialize_money")]
    pub amount: BigDecimal,
}

// Request DTOs
#[derive(Debug, Clone, Deserialize, Validate)]
#[validate(schema(function = "validate_transaction_request"))]
pub struct CreateTransactionRequest {
    pub account_id: Uuid,
    pub category_id: Option<Uuid>,

    #[validate(length(
        min = 1,
        max = 255,
        message = "Title must be between 1 and 255 characters"
    ))]
    pub title: String,

    /// Amount must be non-zero (can be negative for expenses)
    #[validate(custom(function = "validate_decimal_not_zero"))]
    #[serde(deserialize_with = "crate::utils::decimal::deserialize_money")]
    pub amount: BigDecimal,

    pub date: DateTime<Utc>,

    #[validate(length(max = 1000, message = "Notes must not exceed 1000 characters"))]
    pub notes: Option<String>,

    /// Optional splits for shared transactions
    /// Each split must have a positive amount, and total splits must not exceed transaction amount
    #[validate(nested)]
    pub splits: Option<Vec<TransactionSplitInput>>,

    /// When true, splits are recorded in MOC but the automatic upstream
    /// split-provider (e.g. Splitwise) sync is skipped. Defaults to false,
    /// preserving the existing behaviour of syncing on create.
    #[serde(default)]
    pub skip_split_sync: bool,

    /// Records WHICH saved group this transaction was split by. Not an instruction.
    ///
    /// ⛔ Omitting `splits` does NOT generate anything. This doc used to say "equal shares
    /// are generated for every member plus the owner", which was true until the 2026-12-12
    /// ruling deleted every derivation arm -- and it then sat on the public request type,
    /// telling an API caller the server would do arithmetic it no longer does.
    ///
    /// ⇒ So: send `splits` with the group, or get a transaction labelled with a group and no
    /// rows. The client computes the division (`features/transactions/lib/ledger.ts`) and the
    /// server validates what arrives.
    #[serde(default)]
    pub split_group_id: Option<Uuid>,

    /// Divide the transaction between categories (#348): none, or two or more parts that
    /// add up to `amount`. `category_id` is then ignored, because the parts have their own.
    #[serde(default)]
    pub parts: Option<Vec<TransactionPartInput>>,

    /// Makes it a payment between the user and other people (#364), which counts as neither
    /// income nor spending. `splits` must then add up to `amount` exactly.
    #[serde(default)]
    pub payment: Option<PaymentInfo>,

    /// What to do with the split on each provider (#365), in place of `skip_split_sync`.
    #[serde(default)]
    pub split_links: Vec<super::split_link::SplitLinkInput>,
}

// Custom validator for amount not being zero
/// A transaction amount may be negative (an expense) or positive (income) but never zero.
fn validate_decimal_not_zero(amount: &BigDecimal) -> Result<(), validator::ValidationError> {
    use bigdecimal::Zero;
    if amount.is_zero() {
        let mut error = validator::ValidationError::new("amount_zero");
        error.message = Some("Amount cannot be zero".into());
        return Err(error);
    }
    Ok(())
}

// Schema-level validation for CreateTransactionRequest
fn validate_transaction_request(
    req: &CreateTransactionRequest,
) -> Result<(), validator::ValidationError> {
    if let Some(ref splits) = req.splits {
        // Validate each split
        for split in splits {
            split.validate().map_err(|_| {
                let mut error = validator::ValidationError::new("invalid_split");
                error.message = Some("One or more splits are invalid".into());
                error
            })?;
        }
    }

    // ⛔ CALLED UNCONDITIONALLY, INCLUDING WITH NO SPLITS AT ALL.
    //
    // This was inside the `if let` above, so a create with no `splits` never reached it and
    // the amount's 2dp check never ran -- an amount of -33.333333333333336 was accepted and
    // stored as -33.33. The sum check is vacuous on an empty slice by design (nothing to
    // sum); the AMOUNT check is not, and it lives in the same function.
    //
    // ⇒ Exact decimals. ⛔ NOT "normalised to 2dp at the DTO boundary" -- that is what this
    // comment used to say, and if it were true the scale check below would be dead code.
    // `deserialize_money` is EXACT: a typed `25.01` arrives as `25.01` and a computed
    // `33.333333333333336` arrives with all its digits. The 2dp rule is enforced by
    // `validate_splits_sum`, not by the deserialiser, which is why it has to run on every
    // path including this one.
    let split_amounts: Vec<BigDecimal> = req
        .splits
        .as_ref()
        .map(|splits| splits.iter().map(|s| s.amount.clone()).collect())
        .unwrap_or_default();
    transaction_split::validate_splits_sum(&split_amounts, &req.amount)?;
    Ok(())
}

#[derive(Debug, Deserialize, Validate)]
pub struct UpdateTransactionRequest {
    pub account_id: Option<Uuid>,

    /// Absent leaves the category alone, `null` removes it, a value sets it (#324).
    #[serde(default, deserialize_with = "deserialize_nullable")]
    pub category_id: Option<Option<Uuid>>,

    #[validate(length(
        min = 1,
        max = 255,
        message = "Title must be between 1 and 255 characters"
    ))]
    pub title: Option<String>,

    /// Amount must be non-zero if provided
    // `validator` unwraps the Option and hands the inner value to the function.
    #[validate(custom(function = "validate_decimal_not_zero"))]
    #[serde(
        default,
        deserialize_with = "crate::utils::decimal::deserialize_money_opt"
    )]
    pub amount: Option<BigDecimal>,

    pub date: Option<DateTime<Utc>>,

    /// Absent (or `null`) leaves the notes alone, `""` empties them. The empty string is
    /// stored, not NULL: a push reads the stored notes, and it only empties the notes on
    /// the split provider when there is a value to send (#324).
    #[validate(length(max = 1000, message = "Notes must not exceed 1000 characters"))]
    pub notes: Option<String>,

    #[validate(nested)]
    pub splits: Option<Vec<TransactionSplitInput>>,

    /// Set, change, or clear the split group.
    ///
    /// Absent leaves it alone, `null` clears it, a value sets it.
    ///
    /// The double-`Option` is load-bearing twice over. First, this struct has no
    /// `#[serde(deny_unknown_fields)]` — deliberately, because the frontend posts
    /// create-shaped bodies to the update endpoint, so rejecting unknown fields here
    /// would break an existing contract — which means a field MISSING from this struct
    /// is accepted, dropped, and answered with a 200. Second, a plain `Option` could
    /// not express "clear", because the repository applies updates under
    /// `if let Some(..)`, which makes a JSON `null` a no-op.
    #[serde(default, deserialize_with = "deserialize_nullable")]
    pub split_group_id: Option<Option<Uuid>>,

    /// New expense details of a "paid by others" transaction, applied before the rest.
    ///
    /// `PUT /debt-transactions/:id/metadata` saves the same thing without pushing it, so
    /// an edit of both needed two requests, and declining the second one's external writes
    /// (#114) left the first saved.
    #[serde(default)]
    pub expense_details:
        Option<crate::models::debt_transaction_metadata::UpdateExpenseDetailsRequest>,

    /// The parts the transaction is divided into (#348). Absent leaves them alone, `[]`
    /// goes back to one category (`category_id`), two or more replace them.
    ///
    /// While a transaction has parts, a request without them can't change its amount, nor
    /// set a `category_id` other than the one it was read with.
    #[serde(default)]
    pub parts: Option<Vec<TransactionPartInput>>,

    /// Absent leaves it what it is, `null` makes a payment an ordinary transaction again, a
    /// value makes it a payment (#364).
    #[serde(default, deserialize_with = "deserialize_nullable")]
    pub payment: Option<Option<PaymentInfo>>,

    /// What to do with the split on a provider it is not linked on yet (#365). Absent
    /// states nothing.
    pub split_links: Option<Vec<super::split_link::SplitLinkInput>>,
}

/// Deserialize a double-`Option`: absent stays `None`, `null` becomes `Some(None)`, a value
/// becomes `Some(Some(v))`.
fn deserialize_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

/// Page size when a list request names no `limit`.
pub const DEFAULT_LIST_LIMIT: i64 = 50;
/// Largest page a list request may ask for. A bigger `limit` is refused with a
/// 422, never quietly shortened (#87).
pub const MAX_LIST_LIMIT: i64 = 1000;

// Filter for querying transactions (renamed from TransactionFilters to match mod.rs export)
#[derive(Debug, Clone, Default, Deserialize, Validate)]
pub struct TransactionFilter {
    /// One or more account ids; the query string accepts a comma-separated list.
    #[serde(default, deserialize_with = "deserialize_uuid_list")]
    pub account_id: Option<Vec<Uuid>>,
    /// One or more category ids, comma-separated; `uncategorised` matches rows
    /// with no category and can be combined with ids.
    #[serde(default, deserialize_with = "deserialize_category_filter")]
    pub category_id: Option<CategoryFilter>,

    /// Rows paid by someone else (a debt_transaction_metadata row exists):
    /// `only` keeps just those, `exclude` drops them.
    pub paid_by_others: Option<PaidByOthers>,
    pub start_date: Option<DateTime<Utc>>,
    pub end_date: Option<DateTime<Utc>>,

    /// Filter by person: returns transactions that have a split involving this person
    pub person_id: Option<Uuid>,

    /// Minimum amount filter (can be negative)
    pub min_amount: Option<f64>,

    /// Maximum amount filter (can be negative)
    pub max_amount: Option<f64>,

    /// Search term for title or notes
    #[validate(length(max = 100, message = "Search term must not exceed 100 characters"))]
    pub search: Option<String>,

    /// Pagination: limit (1 to `MAX_LIST_LIMIT`), honoured exactly.
    #[validate(range(
        min = 1,
        max = MAX_LIST_LIMIT,
        message = "Limit must be between 1 and 1000"
    ))]
    pub limit: Option<i64>,

    /// Pagination: offset
    #[validate(range(min = 0, message = "Offset must be non-negative"))]
    pub offset: Option<i64>,

    /// Filter by soft-delete status (None or Some(false) = active, Some(true) = deleted)
    pub is_deleted: Option<bool>,

    /// Exclude a single transaction by id (e.g. never return the row you are
    /// finding a counterpart for). Generic.
    pub exclude_id: Option<Uuid>,

    /// Filter on transfer membership. Some(false) excludes rows already part of
    /// a transfer (either leg); Some(true) keeps only those. Generic.
    pub in_transfer: Option<bool>,

    /// Filter on split presence. Some(false) excludes rows that have splits;
    /// Some(true) keeps only those. Generic, and cheaper than a per-row lookup.
    pub has_splits: Option<bool>,

    /// Filter on being divided between categories: Some(false) excludes those rows,
    /// Some(true) keeps only them. Generic.
    pub has_parts: Option<bool>,

    /// Keep only rows of this amount sign: `positive` (credits) or `negative`
    /// (debits). The convert picker passes the OPPOSITE sign to the transaction
    /// being converted, computed client-side. Generic.
    pub sign: Option<AmountSign>,

    /// When set, order results by closeness of the absolute amount to this
    /// value, in SQL so the ordering runs BEFORE the LIMIT and the cap keeps the
    /// closest matches rather than the most recent ones. Generic.
    pub closest_to: Option<f64>,
}

/// `paid_by_others` filter value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaidByOthers {
    Only,
    Exclude,
}

/// Parsed `category_id` filter: explicit ids and/or "no category".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CategoryFilter {
    pub ids: Vec<Uuid>,
    pub uncategorised: bool,
}

impl CategoryFilter {
    pub fn ids(ids: Vec<Uuid>) -> Self {
        Self {
            ids,
            uncategorised: false,
        }
    }

    pub fn matches(&self, category_id: Option<Uuid>) -> bool {
        category_id.map_or(self.uncategorised, |id| self.ids.contains(&id))
    }
}

fn split_list(raw: &str) -> impl Iterator<Item = &str> {
    raw.split(',').map(str::trim).filter(|s| !s.is_empty())
}

fn deserialize_uuid_list<'de, D>(deserializer: D) -> Result<Option<Vec<Uuid>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Option<String> = Option::deserialize(deserializer)?;
    let Some(raw) = raw else { return Ok(None) };
    let ids = split_list(&raw)
        .map(|s| {
            Uuid::parse_str(s)
                .map_err(|_| serde::de::Error::custom(format!("invalid account_id: {}", s)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(if ids.is_empty() { None } else { Some(ids) })
}

fn deserialize_category_filter<'de, D>(deserializer: D) -> Result<Option<CategoryFilter>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Option<String> = Option::deserialize(deserializer)?;
    let Some(raw) = raw else { return Ok(None) };
    let mut filter = CategoryFilter::default();
    for part in split_list(&raw) {
        if part.eq_ignore_ascii_case("uncategorised") || part.eq_ignore_ascii_case("uncategorized")
        {
            filter.uncategorised = true;
        } else {
            let id = Uuid::parse_str(part)
                .map_err(|_| serde::de::Error::custom(format!("invalid category_id: {}", part)))?;
            filter.ids.push(id);
        }
    }
    Ok(if filter.ids.is_empty() && !filter.uncategorised {
        None
    } else {
        Some(filter)
    })
}

/// Amount-sign filter for the transactions list. Deserializes from the query
/// string as `positive` / `negative`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AmountSign {
    Positive,
    Negative,
}

/// Query parameters for the delete transaction endpoint
#[derive(Debug, Deserialize)]
pub struct DeleteTransactionQuery {
    /// If true, permanently delete instead of soft-delete
    pub is_permanent: Option<bool>,
}

// Response DTOs
#[derive(Debug, Serialize, Deserialize)]
pub struct TransactionResponse {
    pub id: Uuid,
    pub user_id: Uuid,
    pub account_id: Uuid,
    /// Of a divided transaction, the category of its largest part.
    pub category_id: Option<Uuid>,
    pub title: String,
    /// BigDecimal as string for JSON serialization
    pub amount: String,
    pub date: DateTime<Utc>,
    pub notes: Option<String>,
    /// Splits associated with this transaction
    pub splits: Option<Vec<TransactionSplitResponse>>,
    /// Debt metadata — populated for "paid by others" transactions, null otherwise
    pub debt_metadata: Option<super::debt_transaction_metadata::DebtMetadataResponse>,
    /// Transfer metadata — populated when this transaction is part of an account-to-account transfer
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transfer_info: Option<crate::models::TransferInfo>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Timestamp when the transaction was soft-deleted (None if not deleted)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<DateTime<Utc>>,
    /// Computed date when the transaction will be permanently purged (None if not deleted)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permanent_delete_at: Option<DateTime<Utc>>,
    /// The split group this transaction was split by, or null for a free-form split.
    ///
    /// Always serialised, including when null: a client needs to tell "no group" from
    /// "the server does not know about groups", and omitting the key conflates them.
    pub split_group_id: Option<Uuid>,
    /// Trash only: expenses a split provider still has, or may have, although this
    /// transaction was deleted. One sync record per expense, with the reason (#262).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remaining_expenses: Vec<super::split_sync_record::SplitSyncStatusResponse>,
    /// Set when it is a payment between the user and other people, so neither income nor
    /// spending (#364).
    #[serde(default)]
    pub payment: Option<PaymentInfo>,
    /// The parts it is divided into, each with its own category (#348). Empty when it has
    /// one category.
    #[serde(default)]
    pub parts: Vec<TransactionPartResponse>,
    /// In a list filtered by category, what the matching parts of a divided transaction
    /// add up to: totals of that list count this instead of `amount`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched: Option<MatchedParts>,
    /// In the answer to a save that had `split_links`: how each of them ended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub split_links: Vec<super::split_link::SplitLinkResult>,
}

impl From<Transaction> for TransactionResponse {
    fn from(transaction: Transaction) -> Self {
        TransactionResponse {
            id: transaction.id,
            user_id: transaction.user_id,
            account_id: transaction.account_id,
            category_id: transaction.category_id,
            title: transaction.title,
            amount: format!("{:.2}", transaction.amount),
            date: transaction.date,
            notes: transaction.notes,
            splits: None,        // Populated separately when needed
            debt_metadata: None, // Populated separately from LEFT JOIN
            transfer_info: None, // Populated separately from transfers table
            created_at: transaction.created_at,
            updated_at: transaction.updated_at,
            deleted_at: transaction.deleted_at,
            permanent_delete_at: None, // Computed in service layer
            split_group_id: transaction.split_group_id,
            remaining_expenses: Vec::new(), // Populated by the handler for the trash
            payment: None,                  // Populated by `transaction_service::attach_details`
            parts: Vec::new(),              // Populated by `transaction_parts::attach`
            matched: None,
            split_links: Vec::new(),
        }
    }
}

impl From<crate::repositories::transaction::TransactionWithDebtInfo> for TransactionResponse {
    fn from(info: crate::repositories::transaction::TransactionWithDebtInfo) -> Self {
        let debt_metadata = if let (Some(payer_id), Some(payer_name)) =
            (info.payer_person_id, info.payer_person_name)
        {
            // Parse expense_participants from JSONB
            let participants = info.expense_participants.and_then(|json| {
                serde_json::from_value::<
                    Vec<super::debt_transaction_metadata::ExpenseParticipantResponse>,
                >(json)
                .ok()
            });

            let total_cost = info
                .total_cost
                .map(|tc| format!("{:.2}", tc))
                .unwrap_or_else(|| "0.00".to_string());

            Some(super::debt_transaction_metadata::DebtMetadataResponse {
                payer_person_id: payer_id,
                payer_person_name: payer_name,
                currency: info.currency,
                total_cost,
                expense_participants: participants,
            })
        } else {
            None
        };

        let deleted_at = info.transaction.deleted_at;

        TransactionResponse {
            id: info.transaction.id,
            user_id: info.transaction.user_id,
            account_id: info.transaction.account_id,
            category_id: info.transaction.category_id,
            title: info.transaction.title,
            amount: format!("{:.2}", info.transaction.amount),
            date: info.transaction.date,
            notes: info.transaction.notes,
            splits: None, // Populated separately when needed
            debt_metadata,
            transfer_info: None, // Populated separately from transfers table
            created_at: info.transaction.created_at,
            updated_at: info.transaction.updated_at,
            deleted_at,
            permanent_delete_at: None, // Computed in service layer
            split_group_id: info.transaction.split_group_id,
            remaining_expenses: Vec::new(), // Populated by the handler for the trash
            payment: None,                  // Populated by `transaction_service::attach_details`
            parts: Vec::new(),              // Populated by `transaction_parts::attach`
            matched: None,
            split_links: Vec::new(),
        }
    }
}

/// Maximum ids accepted by `POST /transactions/bulk-delete`.
pub const BULK_DELETE_MAX: usize = 500;

/// POST /transactions/bulk-delete body.
#[derive(Debug, Deserialize)]
pub struct BulkDeleteTransactionsRequest {
    pub ids: Vec<Uuid>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct BulkDeleteFailure {
    pub id: Uuid,
    pub error: String,
}

/// Result of a bulk soft delete. `deleted_ids` includes the partner leg of any
/// transfer (both legs are always deleted together); `deleted` is its length.
#[derive(Debug, Serialize, Deserialize, Default)]
pub struct BulkDeleteTransactionsResponse {
    pub deleted: usize,
    pub deleted_ids: Vec<Uuid>,
    pub failed: Vec<BulkDeleteFailure>,
}
