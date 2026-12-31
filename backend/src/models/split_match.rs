//! What a split that is about to be saved may already be on a split provider (#365).

use std::collections::HashSet;

use bigdecimal::{BigDecimal, Zero};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::errors::ApiError;
use crate::models::debt_transaction_metadata::ExpenseParticipantInput;
use crate::models::transaction::TransactionSplitInput;
use crate::models::transaction_split::validate_splits_sum;
use crate::types::{CurrencyCode, SplitProviderType};
use crate::utils::decimal::{deserialize_money, deserialize_money_opt};

const MAX_ROWS: usize = 1000;

/// The transactions to look for, all in one request: rows with the same person share one
/// read of the provider.
#[derive(Debug, Clone, Deserialize)]
pub struct SplitMatchRequest {
    /// Between 1 and [`MAX_ROWS`]
    pub rows: Vec<SplitMatchRow>,
}

/// One transaction as it would be saved.
#[derive(Debug, Clone, Deserialize)]
pub struct SplitMatchRow {
    /// The caller's own name for the row, repeated in the answer
    pub key: String,
    /// Set when the transaction exists already
    pub transaction_id: Option<Uuid>,
    #[serde(default)]
    pub title: String,
    /// Signed as it is saved: negative for an expense
    #[serde(deserialize_with = "deserialize_money")]
    pub amount: BigDecimal,
    pub date: DateTime<Utc>,
    /// The user's own account. Left out for something someone else paid.
    pub account_id: Option<Uuid>,
    #[serde(default)]
    pub splits: Vec<TransactionSplitInput>,
    /// It is saved with `payment` set
    #[serde(default)]
    pub is_payment: bool,
    /// Set instead of `account_id` and `splits` for something someone else paid
    pub paid_by_other: Option<PaidByOther>,
}

/// As in `CreateDebtTransactionRequest`.
#[derive(Debug, Clone, Deserialize)]
pub struct PaidByOther {
    pub payer_person_id: Uuid,
    pub currency: Option<CurrencyCode>,
    #[serde(default, deserialize_with = "deserialize_money_opt")]
    pub total_cost: Option<BigDecimal>,
    pub expense_participants: Option<Vec<ExpenseParticipantInput>>,
}

impl SplitMatchRequest {
    /// Refuses what a save would refuse, naming the row.
    pub fn check(&self) -> Result<(), ApiError> {
        if self.rows.is_empty() || self.rows.len() > MAX_ROWS {
            return Err(ApiError::Validation(format!(
                "Send between 1 and {MAX_ROWS} rows"
            )));
        }
        let mut keys = HashSet::new();
        for row in &self.rows {
            if !keys.insert(row.key.as_str()) {
                return Err(ApiError::Validation(format!(
                    "Every row needs its own key; {:.50} is there twice",
                    row.key
                )));
            }
            row.check()
                .map_err(|why| ApiError::Validation(format!("Row {:.50}: {why}", row.key)))?;
        }
        Ok(())
    }
}

impl SplitMatchRow {
    fn check(&self) -> Result<(), String> {
        if self.amount.is_zero() {
            return Err("Amount cannot be zero".to_string());
        }
        match (&self.account_id, &self.paid_by_other) {
            (Some(_), None) => {}
            (None, Some(_)) if self.splits.is_empty() => {}
            _ => return Err("Send either account_id with splits, or paid_by_other".to_string()),
        }
        let mut people = HashSet::new();
        for split in &self.splits {
            if !people.insert(split.person_id) {
                return Err("Duplicate person_id in splits".to_string());
            }
            split
                .validate()
                .map_err(|_| "Every share must be more than zero".to_string())?;
        }
        let shares: Vec<BigDecimal> = self.splits.iter().map(|s| s.amount.clone()).collect();
        validate_splits_sum(&shares, &self.amount)
            .map_err(|e| e.message.unwrap_or("Invalid splits".into()).to_string())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SplitMatchResponse {
    /// In the order they were sent
    pub rows: Vec<RowMatches>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RowMatches {
    pub key: String,
    /// One entry for each provider with somebody of this split on it
    pub providers: Vec<ProviderMatches>,
    /// People of this split who are on no provider
    pub not_connected: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderMatches {
    pub provider_type: SplitProviderType,
    pub status: MatchStatus,
    /// Why it is `unreachable` or `blocked`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The expense it is linked to, when it is `linked`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked_expense_id: Option<String>,
    /// Names this answer: it changes when the split's own figures or any suggestion do.
    /// Set when it was `checked`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
    /// What to pick unless the user says otherwise. `None` when they have to pick.
    pub preselected: Option<Preselected>,
    /// Best match first
    pub suggestions: Vec<Suggestion>,
    /// Expenses of these days with the same people that could not be compared, because
    /// there is no exchange rate or their figures can't be read
    pub not_compared: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchStatus {
    Checked,
    /// It could not be read. That says nothing about what is there.
    Unreachable,
    /// The transaction has its expense already, so there is nothing to pick
    Linked,
    /// Nothing can be sent there as the split is now
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Preselected {
    Link { expense_id: String },
    Create,
}

/// An expense on the provider that is like the split.
#[derive(Debug, Clone, Serialize)]
pub struct Suggestion {
    pub expense_id: String,
    pub title: String,
    pub date: String,
    pub cost: String,
    pub currency: String,
    /// Web link to the expense
    pub expense_url: Option<String>,
    /// It says the same as the split, on a close date
    pub exact: bool,
    /// How it differs. An exact match can still be some days apart.
    pub reasons: Vec<MatchReason>,
    /// Everyone who paid or owes something
    pub people: Vec<ExpensePerson>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MatchReason {
    /// In another currency. `converted` is what is compared, in the split's currency at
    /// today's rate.
    Currency { converted: String },
    /// The expense's amount minus the split's
    Amount { difference: String },
    /// The money goes the other way
    Direction,
    /// Not the same people
    People,
    /// The same people and amount, divided differently
    Shares,
    /// Calendar days it is later than the split; negative when it is earlier
    Date { days: i64 },
}

#[derive(Debug, Clone, Serialize)]
pub struct ExpensePerson {
    pub name: String,
    pub is_you: bool,
    pub paid: String,
    pub owed: String,
}
