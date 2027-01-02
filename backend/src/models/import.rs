//! Data models for importing statements

use bigdecimal::BigDecimal;
use chrono::{DateTime, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::services::statement::{Statement, StatementError, StatementRow};
use crate::types::{ConfidenceLevel, CurrencyCode};

const NOON: NaiveTime = match NaiveTime::from_hms_opt(12, 0, 0) {
    Some(noon) => noon,
    None => NaiveTime::MIN,
};

/// What came of reading a PDF. A locked or unknown file is an answer, not a failed request:
/// the person goes on from there.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementAnswer {
    Statement(Statement),
    /// The file holds several accounts, and the person picks one.
    Accounts(Vec<Statement>),
    Problem(StatementProblem),
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StatementProblem {
    #[serde(flatten)]
    pub error: StatementError,
    /// The same in words.
    pub message: String,
}

impl From<Result<Vec<Statement>, StatementError>> for StatementAnswer {
    fn from(read: Result<Vec<Statement>, StatementError>) -> Self {
        match read {
            Ok(mut read) if read.len() == 1 => Self::Statement(read.remove(0)),
            Ok(accounts) => Self::Accounts(accounts),
            Err(error) => Self::Problem(StatementProblem {
                message: error.to_string(),
                error,
            }),
        }
    }
}

/// Rows read from a statement, to compare with what is in the account.
#[derive(Debug, Deserialize)]
pub struct CheckRowsRequest {
    pub account_id: Uuid,
    /// The currency the statement is in. It has to be the account's.
    pub currency: CurrencyCode,
    pub rows: Vec<StatementRow>,
}

/// A row of a statement, ready for review
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedTransaction {
    /// Temporary ID for frontend tracking (not stored in database)
    pub temp_id: String,
    /// Transaction title (merchant name)
    pub title: String,
    /// Transaction amount (negative for expenses, positive for income)
    pub amount: BigDecimal,
    /// Transaction date and time
    pub date: DateTime<Utc>,
    /// Notes (includes statement ID and card number)
    pub notes: Option<String>,
    /// Original currency if different from account currency
    pub original_currency: Option<String>,
    /// Original amount before currency conversion
    pub original_amount: Option<BigDecimal>,
    /// Whether the transaction passed validation
    pub is_valid: bool,
    /// Validation error messages if any
    pub validation_errors: Option<Vec<String>>,
    /// Whether this might be a duplicate
    pub is_potential_duplicate: bool,
    /// Duplicate match details if found
    pub duplicate_match: Option<DuplicateMatch>,
}

impl From<StatementRow> for ParsedTransaction {
    fn from(row: StatementRow) -> Self {
        // A statement gives no time. Noon is the same day for nearly everyone, and a row from
        // today must not end up later than now.
        let noon = row.date.and_time(NOON).and_utc();
        let now = Utc::now();
        let today = row.date == now.date_naive();
        Self {
            temp_id: Uuid::new_v4().to_string(),
            title: row.title,
            amount: row.amount,
            date: if today { noon.min(now) } else { noon },
            notes: None,
            original_currency: None,
            original_amount: None,
            is_valid: true,
            validation_errors: None,
            is_potential_duplicate: false,
            duplicate_match: None,
        }
    }
}

/// Information about a potential duplicate transaction
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateMatch {
    /// ID of the existing transaction in database
    pub transaction_id: Uuid,
    /// Confidence level of the match
    pub confidence: ConfidenceLevel,
    /// Fields that matched
    pub matched_on: Vec<String>,
    /// Date of the existing transaction
    pub matched_date: DateTime<Utc>,
}

/// Summary statistics for parsed transactions
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportSummary {
    /// Total number of transactions
    pub total: usize,
    /// Number of income transactions
    pub income: usize,
    /// Number of expense transactions
    pub expenses: usize,
    /// Number of potential duplicates
    pub duplicates: usize,
    /// Number of invalid transactions
    pub invalid: usize,
}

/// Rows to review, from either kind of file
#[derive(Debug, Serialize, Deserialize)]
pub struct ParseResponse {
    pub success: bool,
    pub data: ParseData,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errors: Option<Vec<String>>,
}

/// Data payload for parse response
#[derive(Debug, Serialize, Deserialize)]
pub struct ParseData {
    pub account_id: Uuid,
    pub transactions: Vec<ParsedTransaction>,
    pub summary: ImportSummary,
}
