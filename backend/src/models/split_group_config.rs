use chrono::{DateTime, Utc};
use diesel::{Identifiable, Insertable, Queryable, Selectable};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use validator::Validate;

use crate::schema::split_group_configs;
use crate::types::SplitProviderType;

/// Maps a MOC split group onto a group that already exists on a provider.
///
/// Mirrors `person_split_configs` (person -> provider -> `external_user_id`) as
/// group -> provider -> `external_group_id`. This is what makes the pushed expense
/// land in the Splitwise group the owner already shares with those people, instead
/// of in the "Non-group expenses" bucket.
///
/// Unlike `person_split_configs`, which is `UNIQUE(person_id)` and therefore allows
/// exactly one provider per person for all time, this is unique on
/// `(split_group_id, split_provider_id)`, so one group can be mapped on both
/// providers.
#[derive(Debug, Clone, Serialize, Deserialize, Queryable, Selectable, Identifiable)]
#[diesel(table_name = split_group_configs)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct SplitGroupConfig {
    pub id: Uuid,
    pub split_group_id: Uuid,
    pub split_provider_id: Uuid,
    pub external_group_id: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = split_group_configs)]
pub struct NewSplitGroupConfig {
    pub split_group_id: Uuid,
    pub split_provider_id: Uuid,
    pub external_group_id: String,
}

// Request DTOs

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct SetSplitGroupConfigRequest {
    pub split_provider_id: Uuid,
    #[validate(length(min = 1, max = 255))]
    pub external_group_id: String,
}

// Response DTOs

#[derive(Debug, Serialize, Deserialize)]
pub struct SplitGroupConfigResponse {
    pub id: Uuid,
    pub split_group_id: Uuid,
    pub split_provider_id: Uuid,
    pub provider_type: SplitProviderType,
    pub external_group_id: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl SplitGroupConfigResponse {
    /// Build a response from a row plus the provider type it belongs to.
    ///
    /// Deliberately NOT a `From<SplitGroupConfig>` impl. `PersonSplitConfigResponse`
    /// does that, and has to hardcode `provider_type: SplitProviderType::Splitwise`
    /// as a placeholder that every caller must remember to overwrite
    /// (`handlers/people.rs:300` and `:334` both do). Taking the provider type as an
    /// argument makes forgetting it a compile error instead of a wrong answer.
    pub fn new(config: SplitGroupConfig, provider_type: SplitProviderType) -> Self {
        Self {
            id: config.id,
            split_group_id: config.split_group_id,
            split_provider_id: config.split_provider_id,
            provider_type,
            external_group_id: config.external_group_id,
            created_at: config.created_at,
            updated_at: config.updated_at,
        }
    }
}
