//! What a request writes outside Master of Coin: listing it first, and keeping to the list.
//!
//! The web app asks before every write (`X-External-Writes: ask`). The request is then
//! REHEARSED ([`rehearsal`]): the same router and handlers run it against a database
//! transaction that is rolled back and split providers that record writes instead of
//! sending them ([`recorder`]). What they recorded is the list the user confirms, so it
//! cannot disagree with the code that does the writing.
//!
//! The request that then runs for real reaches the providers through [`guard`], which
//! refuses every write that was not on the list. A path the rehearsal missed, or a state
//! that changed in between, ends in a visible failed sync, never in a silent write.
//!
//! Requests without the header (API keys, scripts) are not affected.

pub mod guard;
pub mod recorder;
pub mod rehearsal;

use std::sync::Arc;

use bigdecimal::BigDecimal;
use blake2::{Blake2b, Digest, digest::consts::U8};
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;

use crate::services::split_provider::{
    CreateExternalExpense, CreateExternalGroup, UpdateExternalExpense,
};
use crate::types::SplitProviderType;

pub use guard::ConfirmedWrites;
pub use recorder::WriteLog;

/// Token that stands for "whatever could not be previewed". Confirming it lifts the guard.
pub const UNPREVIEWED: &str = "unpreviewed";

/// How the current request may write outside Master of Coin.
#[derive(Clone, Default)]
pub enum ExternalWriteMode {
    /// The caller did not ask for a confirmation: API keys, scripts and the worker.
    #[default]
    Unrestricted,
    /// Nothing is sent; writes are recorded here.
    Rehearsal(Arc<WriteLog>),
    /// Only the confirmed writes are sent.
    Confirmed(ConfirmedWrites),
}

impl ExternalWriteMode {
    /// The log to record to, when this request is only a rehearsal.
    ///
    /// Split providers record by themselves. A handler that reaches another service
    /// directly must check this first and record instead of writing.
    pub fn rehearsal(&self) -> Option<&Arc<WriteLog>> {
        match self {
            Self::Rehearsal(log) => Some(log),
            _ => None,
        }
    }

    /// The confirmed tokens a background job has to carry, so the worker keeps to them.
    pub fn tokens_for_job(&self) -> Option<Vec<String>> {
        match self {
            Self::Confirmed(confirmed) => Some(confirmed.tokens()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteAction {
    Create,
    Update,
    Delete,
    Restore,
    /// Create a group, which its members see.
    CreateGroup,
    /// Sign in to a service, which leaves a session there.
    Connect,
    /// Fetch from a bank or a broker in the background.
    Fetch,
    /// The rehearsal could not tell what would happen.
    Unknown,
}

/// One write, described for the person confirming it.
#[derive(Debug, Clone, Serialize)]
pub struct ExternalWrite {
    pub action: WriteAction,
    /// One line saying what happens, e.g. `Update “Dinner” on Splitwise`.
    pub summary: String,
    /// The transaction the expense belongs to. `None` when the request creates it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transaction_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expense_url: Option<String>,
    /// Currency of `total` and of every amount in `people`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// Set when the write changes the currency: the one the `before` amounts are in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency_before: Option<String>,
    pub changes: Vec<FieldChange>,
    /// Everyone else on the expense. The user's own share is left out.
    pub people: Vec<PersonEffect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangedField {
    Title,
    Total,
    Date,
    Group,
}

/// A field of the expense that differs afterwards. `None` means it has no value then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldChange {
    pub field: ChangedField,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// What one person owes on the expense, before and after. Negative means they are owed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PersonEffect {
    pub name: String,
    /// `None` when the expense as it is now could not be read.
    pub owes_before: Option<BigDecimal>,
    pub owes_after: BigDecimal,
    /// `owes_after - owes_before`. `None` also when they are in different currencies.
    pub change: Option<BigDecimal>,
}

/// Identifies one provider write by everything it sends. The rehearsal and the guard both
/// compute it from the provider call itself, so equal tokens mean equal calls.
fn token(
    provider: SplitProviderType,
    call: &str,
    expense_id: &str,
    body: serde_json::Value,
) -> String {
    let text = json!([provider, call, expense_id, body]).to_string();
    hex::encode(Blake2b::<U8>::digest(text.as_bytes()))
}

fn create_token(provider: SplitProviderType, request: &CreateExternalExpense) -> String {
    let mut request = request.clone();
    // Split rows are read without an order, so the same expense can list people differently.
    request
        .users
        .sort_by(|a, b| a.external_user_id.cmp(&b.external_user_id));
    token(provider, "create", "", json!(request))
}

fn update_token(
    provider: SplitProviderType,
    expense_id: &str,
    request: &UpdateExternalExpense,
) -> String {
    let mut request = request.clone();
    if let Some(users) = request.users.as_mut() {
        users.sort_by(|a, b| a.external_user_id.cmp(&b.external_user_id));
    }
    token(provider, "update", expense_id, json!(request))
}

fn create_group_token(provider: SplitProviderType, request: &CreateExternalGroup) -> String {
    let mut request = request.clone();
    request
        .members
        .sort_by(|a, b| a.external_user_id.cmp(&b.external_user_id));
    token(provider, "create_group", "", json!(request))
}

fn delete_token(provider: SplitProviderType, expense_id: &str) -> String {
    token(provider, "delete", expense_id, json!(null))
}

fn undelete_token(provider: SplitProviderType, expense_id: &str) -> String {
    token(provider, "undelete", expense_id, json!(null))
}

/// The provider's name as people know it.
pub fn provider_name(provider: SplitProviderType) -> &'static str {
    match provider {
        SplitProviderType::Splitwise => "Splitwise",
        SplitProviderType::SplitPro => "SplitPro",
    }
}
