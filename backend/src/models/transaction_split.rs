use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use diesel::{Identifiable, Insertable, Queryable, Selectable};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::schema::transaction_splits;

#[derive(Debug, Clone, Serialize, Deserialize, Queryable, Selectable, Identifiable)]
#[diesel(table_name = transaction_splits)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct TransactionSplit {
    pub id: Uuid,
    pub transaction_id: Uuid,
    pub person_id: Uuid,
    pub amount: BigDecimal,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// True when this split's upstream provider (e.g. Splitwise) sync was
    /// intentionally skipped at create time (distinct from "not yet synced").
    pub sync_skipped: bool,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = transaction_splits)]
pub struct NewTransactionSplit {
    pub transaction_id: Uuid,
    pub person_id: Uuid,
    pub amount: BigDecimal,
    pub sync_skipped: bool,
}

#[derive(Debug, Deserialize)]
pub struct CreateTransactionSplit {
    pub transaction_id: Uuid,
    pub person_id: Uuid,
    pub amount: BigDecimal,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTransactionSplit {
    pub person_id: Option<Uuid>,
    pub amount: Option<BigDecimal>,
}

// Request DTOs with validation
#[derive(Debug, Deserialize, Validate)]
pub struct CreateTransactionSplitRequest {
    pub transaction_id: Uuid,
    pub person_id: Uuid,

    /// Amount must be positive and non-zero
    // ⛔ `BigDecimal`, NOT `f64`, with the boundary deserialiser. A string arrives exact; a
    // number is rounded to 2dp on arrival, so the value validated is the value stored.
    #[validate(custom(function = "validate_positive_decimal"))]
    #[serde(deserialize_with = "crate::utils::decimal::deserialize_money")]
    pub amount: BigDecimal,
}

#[derive(Debug, Deserialize, Validate)]
pub struct UpdateTransactionSplitRequest {
    pub person_id: Option<Uuid>,

    /// Amount must be positive and non-zero if provided
    // `validator` unwraps the Option and hands the inner value to the function.
    #[validate(custom(function = "validate_positive_decimal"))]
    #[serde(
        default,
        deserialize_with = "crate::utils::decimal::deserialize_money_opt"
    )]
    pub amount: Option<BigDecimal>,
}

/// `0 <= sum(splits) <= |amount|`, on exact decimals.
///
/// ⛔ NOT `sum == amount`. **The payer has no stored row.** `equal_member_shares` returns one
/// share per member and the payer's portion is the remainder, computed at push time
/// (`split_sync_service.rs`: `payer_owed = abs_amount - total_split`). A four-member group on
/// EUR 100 stores four rows of 20.01 and the payer keeps 19.96; an equality check would
/// reject every correct group split.
///
/// ⛔ AND IT NO LONGER TOUCHES `f64`. The amounts arrive as exact `BigDecimal` from
/// `utils::decimal::deserialize_money`, so the value validated here **is** the value stored.
///
/// ⛔ NOT "normalised to 2dp at the DTO boundary" -- that is what this doc used to claim, and
/// **if it were true the two scale checks below would be dead code.** `deserialize_money` is
/// exact: a typed `25.01` arrives as `25.01` and a computed `33.333333333333336` arrives with
/// all of its digits. The 2dp rule is enforced *here*, by those checks, which is why they have
/// to run on every path. The same false sentence was deleted from `transaction.rs` in the same
/// round; this was its fifth surface.
///
/// That gap was the whole defect class:
///
/// - summing `f64` falsely rejected **13.3% of exact full allocations** — `0.15` as three
///   shares of `0.05` sums to `0.15000000000000002`, which is `> 0.15`, and that case is a
///   reimbursement, which the 2026-12-12 ruling makes legal for the first time;
/// - and nothing rejected a sub-cent share, so `0.495 / 0.495 / 0.51` on EUR 1.50 summed to
///   exactly 1.50 as floats, passed, then stored 1.51 once Postgres applied `DECIMAL(19,2)` —
///   leaving the payer's implied share at **-0.01**, verified against the database.
///
/// A string carrying more than two decimals is refused rather than rounded: a string is a
/// precise assertion and three decimals is a mistake worth naming. A number was already
/// approximate before serde saw it and is rounded at the boundary instead.
pub fn validate_splits_sum(
    splits: &[BigDecimal],
    transaction_amount: &BigDecimal,
) -> Result<(), validator::ValidationError> {
    // ⛔ THE AMOUNT'S SCALE IS CHECKED BEFORE THE EMPTY-SPLITS EARLY RETURN.
    //
    // It used to sit below, so `POST {"amount": -33.333333333333336}` with no splits returned
    // `Ok(())` at the early return and Postgres stored -33.33. `decimal.rs` states in bold
    // that a computed number is REJECTED, NOT ROUNDED -- and on that path it was rounded,
    // silently, which is the exact outcome the whole four-flip rounding argument was about.
    //
    // ⇒ The amount is a property of the request whether or not splits came with it, so its
    // check belongs above anything that returns early on the splits.
    if crate::utils::decimal::is_finer_than_cents(transaction_amount) {
        let mut error = validator::ValidationError::new("amount_scale_too_fine");
        error.message = Some(
            format!(
                "Amount {transaction_amount} is finer than a cent; amounts are stored \
                 to two decimal places"
            )
            .into(),
        );
        return Err(error);
    }

    if splits.is_empty() {
        return Ok(());
    }

    for split in splits {
        if crate::utils::decimal::is_finer_than_cents(split) {
            let mut error = validator::ValidationError::new("split_scale_too_fine");
            error.message = Some(
                format!(
                    "Split amount {split} is finer than a cent; amounts are stored to \
                     two decimal places"
                )
                .into(),
            );
            return Err(error);
        }
    }

    let total: BigDecimal = splits.iter().sum();
    let limit = transaction_amount.abs();

    if total > limit {
        let mut error = validator::ValidationError::new("splits_exceed_amount");
        error.message = Some(
            format!(
                "Sum of splits ({}) cannot exceed transaction amount ({})",
                crate::utils::decimal::money_string(&total),
                crate::utils::decimal::money_string(&limit)
            )
            .into(),
        );
        return Err(error);
    }

    Ok(())
}

// Response DTOs
#[derive(Debug, Serialize, Deserialize)]
pub struct TransactionSplitResponse {
    pub id: Uuid,
    pub person_id: Uuid,
    /// BigDecimal as string for JSON serialization
    pub amount: String,
    /// True when this split's upstream provider sync was intentionally skipped.
    pub sync_skipped: bool,
}

impl From<TransactionSplit> for TransactionSplitResponse {
    fn from(split: TransactionSplit) -> Self {
        TransactionSplitResponse {
            id: split.id,
            person_id: split.person_id,
            amount: format!("{:.2}", split.amount),
            sync_skipped: split.sync_skipped,
        }
    }
}

/// A share must be strictly positive. A zero-share row is noise — omit the person instead.
pub fn validate_positive_decimal(value: &BigDecimal) -> Result<(), validator::ValidationError> {
    if value <= &BigDecimal::from(0) {
        let mut error = validator::ValidationError::new("amount_not_positive");
        error.message = Some("Split amount must be greater than 0".into());
        return Err(error);
    }
    Ok(())
}
