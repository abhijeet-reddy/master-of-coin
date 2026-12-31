//! The parts a transaction is divided into, each with its own category (#348).

use bigdecimal::BigDecimal;
use diesel::Insertable;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::schema::transaction_parts;

#[derive(Debug, Insertable)]
#[diesel(table_name = transaction_parts)]
pub struct NewTransactionPart {
    pub transaction_id: Uuid,
    pub category_id: Option<Uuid>,
    pub amount: BigDecimal,
    pub note: Option<String>,
    pub position: i32,
}

/// One part as a client sends it.
#[derive(Debug, Clone, Deserialize)]
pub struct TransactionPartInput {
    /// `null` is uncategorised, as it is for a whole transaction.
    #[serde(default)]
    pub category_id: Option<Uuid>,
    /// Signed like the transaction: negative for money out.
    #[serde(deserialize_with = "crate::utils::decimal::deserialize_money")]
    pub amount: BigDecimal,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransactionPartResponse {
    pub id: Uuid,
    pub category_id: Option<Uuid>,
    /// Signed like the transaction.
    pub amount: String,
    pub note: Option<String>,
    /// What this part adds to a budget: its size less its proportion of what other people
    /// owe on the whole transaction. Never negative.
    pub user_share: String,
}

/// What the parts matching a list's `category_id` filter add up to.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchedParts {
    /// Signed like the transaction.
    pub amount: String,
    pub user_share: String,
}
