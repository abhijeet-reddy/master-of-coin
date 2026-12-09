use chrono::{DateTime, Utc};
use diesel::{Identifiable, Insertable, Queryable, Selectable};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::schema::{split_group_members, split_groups};
use crate::types::SplitProviderType;

/// A named set of people a transaction can be split by.
///
/// Membership is MOC `people` rows only. The owner is an implicit member of every
/// group and is never stored as a member row, because MOC never stores a split row
/// for the payer: their share is derived at push time as
/// `|transaction.amount| - sum(splits)`. So a group whose Splitwise counterpart has
/// five members holds four member rows here, and an equal split is by FIVE.
#[derive(Debug, Clone, Serialize, Deserialize, Queryable, Selectable, Identifiable)]
#[diesel(table_name = split_groups)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct SplitGroup {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = split_groups)]
pub struct NewSplitGroup {
    pub user_id: Uuid,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Queryable, Selectable, Identifiable)]
#[diesel(table_name = split_group_members)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct SplitGroupMember {
    pub id: Uuid,
    pub split_group_id: Uuid,
    pub person_id: Uuid,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = split_group_members)]
pub struct NewSplitGroupMember {
    pub split_group_id: Uuid,
    pub person_id: Uuid,
}

// ============================================================================
// Request DTOs
// ============================================================================
//
// These carry `#[serde(deny_unknown_fields)]`, which nothing else in `backend/src`
// does. It is deliberate and local, not the start of a repo-wide change: without it
// a typo'd field name returns 200 and silently does nothing, which is the single
// most common way a feature like this ships broken.

// ⛔ NO `Validate` DERIVE AND NO `#[validate]` ATTRIBUTES ON THESE TWO, DELIBERATELY.
//
// They used to carry `#[validate(length(min = 1, max = 100))]` on `name`, and no handler
// ever called `.validate()`, so the attribute did nothing. That is the worse half of
// duplication-drift: a dead rule sitting next to a live one, which the next person to add
// a field will reasonably assume runs.
//
// The live rule is in the handlers and it is STRICTER rather than merely different: it
// trims first, so a name of three spaces is rejected, where `length(min = 1)` would have
// accepted it. Deleting the dead copy rather than wiring it up keeps one implementation of
// one rule -- and the one that survives is the correct one.
//
// `SetSplitGroupConfigRequest` in `models/split_group_config.rs` DOES derive `Validate`
// and its handler DOES call `.validate()`, which is why that one keeps its attributes. No
// type in THIS file needs the derive any more, which is why the import is gone too.

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSplitGroupRequest {
    pub name: String,
    /// People in the group. May be empty at creation; members can be set later.
    /// The owner is NOT listed here and must not be: they are implicit.
    #[serde(default)]
    pub person_ids: Vec<Uuid>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateSplitGroupRequest {
    pub name: Option<String>,
}

/// Replace a group's membership wholesale.
///
/// A whole-set PUT rather than add-one/remove-one endpoints: membership is always
/// edited as a list in the UI, and a single replace cannot leave a half-applied edit.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetSplitGroupMembersRequest {
    pub person_ids: Vec<Uuid>,
}

// ============================================================================
// Response DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitGroupMemberResponse {
    pub person_id: Uuid,
    pub person_name: String,
    /// Whether this person has a `person_split_configs` mapping for the group's
    /// mapped provider. `false` means a push involving this group will be REFUSED,
    /// so the UI can warn before the owner picks the group rather than after.
    pub has_provider_mapping: bool,
}

/// The group's provider mapping, inlined into the group response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitGroupConfigInfo {
    pub split_provider_id: Uuid,
    pub provider_type: SplitProviderType,
    pub external_group_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitGroupResponse {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub members: Vec<SplitGroupMemberResponse>,
    /// How many ways an equal split of this group divides: members plus the owner.
    /// Serialised so the UI never has to re-derive the "+1" and get it wrong.
    pub split_ways: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<SplitGroupConfigInfo>,
    /// Transactions currently labelled with this group.
    pub transaction_count: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<SplitGroup> for SplitGroupResponse {
    fn from(group: SplitGroup) -> Self {
        Self {
            id: group.id,
            user_id: group.user_id,
            name: group.name,
            members: Vec::new(), // Populated by the handler
            split_ways: 1,       // Just the owner until members are populated
            config: None,        // Populated by the handler
            transaction_count: 0,
            created_at: group.created_at,
            updated_at: group.updated_at,
        }
    }
}

/// A group as it exists on the provider, offered so the owner can pick a mapping.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderGroupResponse {
    pub external_group_id: String,
    pub name: String,
    pub members: Vec<ProviderGroupMemberResponse>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderGroupMemberResponse {
    pub external_user_id: String,
    pub full_name: String,
}

/// Server-derived shares for a prospective group split, for the UI to DISPLAY.
///
/// The client performs no share arithmetic: the owner's instruction is that all
/// calculation happens on the backend and the UI only views it. So the preview exists
/// to let the UI show what the split WILL be before the transaction is saved, without
/// re-implementing the rule. Deleting the client-side deriver removed a whole class of
/// defect (two implementations of one rule, drifting by a cent), and this endpoint is
/// what makes that deletion possible rather than merely a loss of function.
///
/// Read-only and writes nothing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitGroupPreviewResponse {
    pub split_group_id: Uuid,
    /// How many ways the amount divides: members plus the owner.
    pub split_ways: i64,
    /// One entry per member, in the order the rows would be created.
    pub members: Vec<SplitGroupPreviewMember>,
    /// The owner's share, which MOC derives and never stores as a split row.
    pub payer_amount: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitGroupPreviewMember {
    pub person_id: Uuid,
    pub person_name: String,
    pub amount: String,
}

/// Query for `GET /split-groups/:id/preview`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SplitGroupPreviewQuery {
    /// Signed transaction amount, as the rest of the API takes it. Treated as a
    /// magnitude: the sign only decides which way the split rows are signed, which
    /// does not change the shares.
    pub amount: f64,
}
