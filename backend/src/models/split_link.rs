//! What to do with a split on each provider, as the user or the client states it (#365).

use chrono::{DateTime, Utc};
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::split_match::ProviderMatches;
use crate::schema::split_link_reviews;
use crate::types::{CurrencyCode, SplitProviderType};

/// One choice in `split_links` of a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitLinkInput {
    pub provider_type: SplitProviderType,
    #[serde(flatten)]
    pub action: SplitLinkAction,
    /// `seen` of the preview the choice was made from. The save then asks again when that
    /// no longer holds. A client that states its choice without it gets that choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SplitLinkAction {
    /// It is this expense. Neither side is changed.
    Link { expense_id: String },
    /// Add a new expense.
    Create,
    /// Never send it. The same as `skip_split_sync`, for one provider.
    Local,
    /// Save it here and ask later.
    Review,
}

/// Why a transaction waits for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewReason {
    NotAsked,
    /// The provider could not be read when it was saved
    Unreachable,
    /// The choice was tried and failed
    LinkFailed,
    /// The transaction was edited after the choice was made
    Changed,
}

impl ReviewReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotAsked => "not_asked",
            Self::Unreachable => "unreachable",
            Self::LinkFailed => "link_failed",
            Self::Changed => "changed",
        }
    }
}

/// A choice that is not carried out yet, or not made yet.
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = split_link_reviews)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct SplitLinkReview {
    pub id: Uuid,
    pub user_id: Uuid,
    pub transaction_id: Uuid,
    pub split_provider_id: Uuid,
    pub choice: Option<serde_json::Value>,
    pub reason: String,
    pub detail: Option<String>,
    pub attempted: bool,
    pub created_at: DateTime<Utc>,
}

impl SplitLinkReview {
    /// The stated choice. One that can't be read counts as not made.
    pub fn stated(&self) -> Option<SplitLinkInput> {
        serde_json::from_value(self.choice.clone()?)
            .inspect_err(|e| tracing::error!("Unreadable split link choice {}: {}", self.id, e))
            .ok()
    }
}

/// How a stated choice ended, in the answer to the save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SplitLinkResult {
    pub provider_type: SplitProviderType,
    pub status: SplitLinkStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expense_id: Option<String>,
    /// Why it waits, in words
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitLinkStatus {
    /// It has its expense now, linked or new
    Synced,
    /// Kept here, as chosen
    Local,
    /// Saved, and waiting for the user
    Waiting,
}

/// A choice that no longer fits what is on the provider. Nothing was saved.
#[derive(Debug, Clone, Serialize)]
pub struct ChangedLink {
    /// The row's title, and its place in the request
    pub title: String,
    pub index: usize,
    pub why: LinkChange,
    /// What is there now, to choose from
    #[serde(flatten)]
    pub now: ProviderMatches,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkChange {
    /// The chosen expense was deleted, linked to another transaction, or is no longer like
    /// this one
    Gone,
    /// A new match appeared, or one of the suggestions was changed
    Changed,
}

/// A split that waits for the user, on one provider.
#[derive(Debug, Clone, Serialize)]
pub struct WaitingLink {
    pub id: Uuid,
    pub transaction_id: Uuid,
    pub title: String,
    pub amount: String,
    pub currency: CurrencyCode,
    pub date: DateTime<Utc>,
    pub account_name: String,
    /// Somebody else paid it
    pub is_debt: bool,
    pub provider_type: SplitProviderType,
    /// `not_asked`, `unreachable`, `link_failed` or `changed`
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The people of the split who are on this provider
    pub people: Vec<String>,
}

/// What the provider has for one waiting split, read when it is asked for.
#[derive(Debug, Clone, Serialize)]
pub struct WaitingMatches {
    pub id: Uuid,
    #[serde(flatten)]
    pub now: ProviderMatches,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResolveLinksRequest {
    pub links: Vec<ResolveLink>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ResolveLink {
    pub id: Uuid,
    #[serde(flatten)]
    pub action: SplitLinkAction,
    #[serde(default)]
    pub seen: Option<String>,
}

/// How one answer ended. The others are not affected.
#[derive(Debug, Clone, Serialize)]
pub struct ResolvedLink {
    pub id: Uuid,
    pub status: ResolveStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolveStatus {
    Synced,
    Local,
    /// It still waits; `detail` says why
    Waiting,
    /// Something changed on the provider since the user looked, so nothing was done
    Changed,
    /// It was answered already, or the transaction is gone
    Gone,
}
