//! A person's balance here next to the balance on the provider they are linked on (#328).
//!
//! Every amount is signed the same way: positive means they owe the user.

use serde::Serialize;
use uuid::Uuid;

use crate::types::SplitProviderType;

#[derive(Debug, Clone, Serialize)]
pub struct BalanceCheck {
    pub person_id: Uuid,
    pub person_name: String,
    pub provider_type: SplitProviderType,
    /// Whether every currency agrees. `None` when the provider's balance is not available.
    pub matches: Option<bool>,
    /// Why the provider's balance is not available. Never reported as 0 instead.
    pub unavailable: Option<String>,
    /// One entry per currency with a balance, or something to explain, on either side.
    /// Nothing is converted. Empty when both sides are settled.
    pub currencies: Vec<CurrencyCheck>,
    /// Why there are no `reasons`, when they were asked for but could not be worked out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasons_unavailable: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CurrencyCheck {
    pub currency: String,
    /// The balance here
    pub balance: String,
    pub provider_balance: Option<String>,
    /// The balance here minus the provider's
    pub difference: Option<String>,
    /// What is not the same on both sides, newest first. They can add up to nothing.
    /// Left out when the reasons were not worked out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasons: Option<Vec<BalanceReason>>,
    /// The part of the difference that `reasons` don't account for
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unexplained: Option<String>,
}

/// One transaction or expense that is not the same on both sides.
#[derive(Debug, Clone, Serialize)]
pub struct BalanceReason {
    pub kind: ReasonKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<ReasonCause>,
    pub title: String,
    pub date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transaction_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_expense_id: Option<String>,
    /// Web link to the expense on the provider
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expense_url: Option<String>,
    /// What it adds to the balance here; `None` when it isn't here in this currency
    pub amount: Option<String>,
    /// What it adds to the balance on the provider
    pub provider_amount: Option<String>,
    /// Its part of the difference
    pub difference: String,
    /// What the last failed sync said
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonKind {
    /// An expense or repayment with no transaction here
    OnlyOnProvider,
    /// A split here with no expense there
    OnlyHere,
    /// Linked to each other, with different amounts between the two people
    AmountsDiffer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCause {
    /// Only here because the user chose not to sync it. Expected, not a fault.
    SyncSkipped,
    /// Only here because the last sync failed
    SyncFailed,
    /// Only here because its expense was deleted on the provider
    ExpenseDeleted,
    /// Only here, and never sent
    NotSynced,
    /// Only on the provider: deleted or no longer split here, and not removed there yet
    NotRemoved,
    /// The linked transaction isn't split with this person
    NotSplitWithThem,
    /// The two sides are in different currencies
    DifferentCurrency,
}
