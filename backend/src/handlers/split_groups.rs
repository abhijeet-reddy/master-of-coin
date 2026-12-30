//! Split group endpoints.
//!
//! A split group is a named set of people a transaction can be split by, mapped onto
//! a group that already exists on a split provider so the pushed expense lands there
//! instead of in the provider's ungrouped bucket.
//!
//! Layering note: these handlers call repositories directly and there is no
//! `split_group_service.rs`. That matches the people feature, which has no
//! `person_service.rs` either. The real logic in this feature lives where it is used:
//! share generation in `transaction_service`, pre-push validation in
//! `split_sync_service`, importing a provider group in `split_group_import_service`.

use axum::{Extension, response::IntoResponse};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::{
        CreateProviderGroupRequest, ImportSplitGroupRequest, NamedRef, ProviderGroupMemberResponse,
        ProviderGroupResponse, SetSplitGroupConfigRequest, SetSplitGroupMembersRequest,
        SplitGroupConfigInfo, SplitGroupConfigResponse, SplitGroupMemberResponse,
        SplitGroupResponse,
        split_group::{CreateSplitGroupRequest, NewSplitGroup, UpdateSplitGroupRequest},
        split_group_config::NewSplitGroupConfig,
    },
    repositories,
    services::{
        split_group_import_service::{self, ImportSource},
        split_provider::{ExternalGroup, SplitProviderError},
        split_sync_service::{SplitSyncService, extract_external_user_id},
    },
    utils,
};
use validator::Validate;

/// Load a group and confirm it belongs to the caller.
///
/// Ownership is enforced here rather than in the repository, matching
/// `handlers/people.rs`.
async fn owned_group(
    state: &AppState,
    user_id: Uuid,
    group_id: Uuid,
) -> Result<crate::models::SplitGroup, ApiError> {
    let group = repositories::split_group::find_by_id(&state.db, group_id).await?;
    if group.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Split group does not belong to user".to_string(),
        ));
    }
    Ok(group)
}

/// Whether a member's split row can be pushed, given the provider the member is mapped to.
///
/// With a group mapping the member must be on that provider. Without one the group pushes
/// ungrouped, but a member mapped to no provider at all is still refused (#106), so any
/// mapping will do and none will not.
fn can_push_member(
    person_provider_id: Option<Uuid>,
    group_config: Option<&SplitGroupConfigInfo>,
) -> bool {
    match (person_provider_id, group_config) {
        (Some(provider_id), Some(config)) => provider_id == config.split_provider_id,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Build the full response for one group: members, mapping, and usage count.
async fn build_group_response(
    state: &AppState,
    group: crate::models::SplitGroup,
) -> Result<SplitGroupResponse, ApiError> {
    let group_id = group.id;
    let members = repositories::split_group::list_members(&state.db, group_id).await?;
    let configs = repositories::split_group_config::list_by_group(&state.db, group_id).await?;

    // The group's ORIGINAL mapping is reported inline: `list_by_group` orders by
    // `(created_at ASC, id ASC)` in the query, so this is deterministic rather than
    // whatever row the database returned first. One per provider is possible by schema;
    // only Splitwise can actually be mapped today, because SplitPro cannot list its groups.
    //
    // ⇒ `config` stays a single value rather than becoming a list. Making it a list is an API
    // shape change that four frontend files read, for a state no code can currently produce --
    // so it waits for a second listable provider, and arrives with a test.
    let config = match configs.into_iter().next() {
        Some(config) => {
            let provider =
                repositories::split_provider::find_by_id(&state.db, config.split_provider_id)
                    .await?;
            provider.map(|provider| SplitGroupConfigInfo {
                split_provider_id: config.split_provider_id,
                provider_type: provider.provider_type,
                external_group_id: config.external_group_id,
            })
        }
        None => None,
    };

    let mut member_responses = Vec::with_capacity(members.len());
    for member in &members {
        let person = repositories::person::find_by_id(&state.db, member.person_id).await?;
        // Whether this person could actually be pushed. A missing mapping means a push
        // will be REFUSED, so the UI can warn before the group is picked rather than
        // after the sync fails.
        let person_provider_id =
            repositories::person_split_config::find_by_person_id(&state.db, member.person_id)
                .await?
                .map(|person_config| person_config.split_provider_id);
        let has_provider_mapping = can_push_member(person_provider_id, config.as_ref());
        member_responses.push(SplitGroupMemberResponse {
            person_id: member.person_id,
            person_name: person.name,
            has_provider_mapping,
            split_provider_id: person_provider_id,
        });
    }

    let transaction_count =
        repositories::split_group::count_transactions(&state.db, group_id).await?;

    let mut response = SplitGroupResponse::from(group);
    // Members plus the owner: the owner is an implicit member of every group and
    // pays a share too, so a four-member group splits five ways.
    response.split_ways = member_responses.len() as i64 + 1;
    response.members = member_responses;
    response.config = config;
    response.transaction_count = transaction_count;
    Ok(response)
}

/// The most people one split group may list (the owner is implicit and not counted).
///
/// Far above any real group, and far below a payload that turns member validation into
/// thousands of sequential queries.
pub const MAX_SPLIT_GROUP_MEMBERS: usize = 100;

/// `?split_provider_id=` on `GET`/`DELETE /split-groups/:id/config`.
#[derive(Debug, Default, Deserialize)]
pub struct SplitGroupConfigQuery {
    pub split_provider_id: Option<Uuid>,
}

/// The one mapping a config request acts on.
///
/// Named provider: that provider's mapping, or 404. No provider named: the group's only
/// mapping, or 404 when it has none. A group mapped on more than one provider is refused
/// with a 422 rather than resolved to whichever mapping sorts first, because an unlink is
/// visible to the other members (`PRINCIPLES.md` principle 1) and must not be guessed.
async fn config_for_request(
    state: &AppState,
    group_id: Uuid,
    query: &SplitGroupConfigQuery,
) -> Result<crate::models::split_group_config::SplitGroupConfig, ApiError> {
    if let Some(provider_id) = query.split_provider_id {
        return repositories::split_group_config::find_by_group_and_provider(
            &state.db,
            group_id,
            provider_id,
        )
        .await?
        .ok_or_else(|| ApiError::NotFound("Split group config not found".to_string()));
    }

    let mut configs = repositories::split_group_config::list_by_group(&state.db, group_id).await?;
    match configs.len() {
        0 => Err(ApiError::NotFound(
            "Split group config not found".to_string(),
        )),
        1 => Ok(configs.remove(0)),
        _ => Err(ApiError::Validation(
            "This split group is mapped on more than one provider. Name the mapping with \
             ?split_provider_id=<provider id>."
                .to_string(),
        )),
    }
}

fn check_member_count(count: usize) -> Result<(), ApiError> {
    if count > MAX_SPLIT_GROUP_MEMBERS {
        return Err(ApiError::Validation(format!(
            "A split group can have at most {} members",
            MAX_SPLIT_GROUP_MEMBERS
        )));
    }
    Ok(())
}

/// Confirm every id is a person belonging to the caller.
///
/// Returns a validation error for a duplicate, or `Forbidden` for a person belonging
/// to someone else. Deliberately does NOT echo the offending id back.
async fn validate_person_ownership(
    state: &AppState,
    user_id: Uuid,
    person_ids: &[Uuid],
) -> Result<(), ApiError> {
    // Checked before anything touches the database: the loop below is one query per id,
    // so an uncapped list is an uncapped number of round trips (#113).
    check_member_count(person_ids.len())?;
    let unique: HashSet<Uuid> = person_ids.iter().copied().collect();
    if unique.len() != person_ids.len() {
        return Err(ApiError::Validation(
            "The same person is listed twice".to_string(),
        ));
    }
    for person_id in &unique {
        let person = repositories::person::find_by_id(&state.db, *person_id).await?;
        if person.user_id != user_id {
            return Err(ApiError::Forbidden(
                "Person does not belong to user".to_string(),
            ));
        }
    }
    Ok(())
}

/// List split groups
/// GET /split-groups
pub async fn list(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
) -> Result<Json<Vec<SplitGroupResponse>>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::debug!("Listing split groups for user {}", user_id);

    let groups = repositories::split_group::list_by_user(&state.db, user_id).await?;
    let group_ids: Vec<Uuid> = groups.iter().map(|group| group.id).collect();

    // Every lookup below is ONE query for all groups, resolved in memory, so the
    // endpoint issues a constant number of queries however many groups and members
    // there are (#110). It used to fan out per group (config, provider, count) and per
    // member (person split config). Pinned by
    // `test_list_split_groups_query_count_is_constant`.
    let all_members =
        repositories::split_group::list_members_for_groups(&state.db, group_ids.clone()).await?;
    let mut members_by_group: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for member in all_members {
        members_by_group
            .entry(member.split_group_id)
            .or_default()
            .push(member.person_id);
    }

    let people = repositories::person::list_by_user(&state.db, user_id).await?;
    let names: HashMap<Uuid, String> = people
        .into_iter()
        .map(|person| (person.id, person.name))
        .collect();

    // The group's ORIGINAL mapping, same rule as `build_group_response`: configs come
    // back ordered `(created_at ASC, id ASC)`, so the first row seen per group wins.
    let configs =
        repositories::split_group_config::list_by_groups(&state.db, group_ids.clone()).await?;
    let mut first_config_by_group: HashMap<Uuid, crate::models::SplitGroupConfig> = HashMap::new();
    for config in configs {
        first_config_by_group
            .entry(config.split_group_id)
            .or_insert(config);
    }

    let provider_ids: Vec<Uuid> = first_config_by_group
        .values()
        .map(|config| config.split_provider_id)
        .collect::<HashSet<Uuid>>()
        .into_iter()
        .collect();
    let provider_types: HashMap<Uuid, _> =
        repositories::split_provider::find_by_ids(&state.db, provider_ids)
            .await?
            .into_iter()
            .map(|provider| (provider.id, provider.provider_type))
            .collect();

    // `person_split_configs` is UNIQUE(person_id): at most one mapping per person.
    let member_person_ids: Vec<Uuid> = members_by_group
        .values()
        .flatten()
        .copied()
        .collect::<HashSet<Uuid>>()
        .into_iter()
        .collect();
    let person_provider: HashMap<Uuid, Uuid> =
        repositories::person_split_config::find_by_person_ids(&state.db, member_person_ids)
            .await?
            .into_iter()
            .map(|person_config| (person_config.person_id, person_config.split_provider_id))
            .collect();

    let mut transaction_counts =
        repositories::split_group::count_transactions_for_groups(&state.db, group_ids).await?;

    let mut responses = Vec::with_capacity(groups.len());
    for group in groups {
        let member_ids = members_by_group.remove(&group.id).unwrap_or_default();
        let config = first_config_by_group.remove(&group.id).and_then(|config| {
            provider_types
                .get(&config.split_provider_id)
                .map(|provider_type| SplitGroupConfigInfo {
                    split_provider_id: config.split_provider_id,
                    provider_type: *provider_type,
                    external_group_id: config.external_group_id,
                })
        });

        let mut member_responses = Vec::with_capacity(member_ids.len());
        for person_id in member_ids {
            let person_provider_id = person_provider.get(&person_id).copied();
            let has_provider_mapping = can_push_member(person_provider_id, config.as_ref());
            member_responses.push(SplitGroupMemberResponse {
                person_id,
                person_name: names
                    .get(&person_id)
                    .cloned()
                    .unwrap_or_else(|| "Unknown".to_string()),
                has_provider_mapping,
                split_provider_id: person_provider_id,
            });
        }

        let transaction_count = transaction_counts.remove(&group.id).unwrap_or(0);

        let mut response = SplitGroupResponse::from(group);
        response.split_ways = member_responses.len() as i64 + 1;
        response.members = member_responses;
        response.config = config;
        response.transaction_count = transaction_count;
        responses.push(response);
    }

    Ok(Json(responses))
}

/// Create a split group
/// POST /split-groups
pub async fn create(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<CreateSplitGroupRequest>,
) -> Result<(StatusCode, Json<SplitGroupResponse>), ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Creating split group for user {}", user_id);

    // Trim BEFORE validating. `#[validate(length(min = 1))]` counts characters, so
    // "   " passed and then stored as "" once trimmed below.
    let name = request.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::Validation(
            "Name must be between 1 and 100 characters".to_string(),
        ));
    }

    validate_person_ownership(&state, user_id, &request.person_ids).await?;

    let group =
        repositories::split_group::create_group(&state.db, NewSplitGroup { user_id, name }).await?;

    if !request.person_ids.is_empty() {
        repositories::split_group::set_members(&state.db, group.id, request.person_ids).await?;
    }

    let response = build_group_response(&state, group).await?;
    Ok((StatusCode::CREATED, Json(response)))
}

/// Create a split group from a group on a split provider
/// POST /split-groups/import
///
/// Reads the provider group again, so the members are the ones it has now and not the ones
/// the caller saw. Nothing is written on the provider.
pub async fn import(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<ImportSplitGroupRequest>,
) -> Result<(StatusCode, Json<SplitGroupResponse>), ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!(
        "Importing a group from provider {} for user {}",
        request.split_provider_id,
        user_id
    );
    check_member_count(request.members.len())?;

    let provider = owned_provider(&state, user_id, request.split_provider_id).await?;
    let remote = provider_groups_for(&state, &provider).await?;
    let own_external_id = remote.own_external_id.ok_or_else(|| {
        ApiError::BadRequest(
            "Your own account on that provider is unknown. Please reconnect it.".to_string(),
        )
    })?;
    let group = remote
        .groups
        .into_iter()
        .find(|group| group.external_group_id == request.external_group_id)
        .ok_or_else(|| {
            ApiError::Validation("That group no longer exists on the provider".to_string())
        })?;

    let source = ImportSource {
        group,
        own_external_id,
    };
    let group =
        split_group_import_service::import_group(&state.db, user_id, source, request).await?;

    let response = build_group_response(&state, group).await?;
    Ok((StatusCode::CREATED, Json(response)))
}

/// Get a split group
/// GET /split-groups/:id
pub async fn get(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(group_id): Path<Uuid>,
) -> Result<Json<SplitGroupResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::debug!("Fetching split group {} for user {}", group_id, user_id);

    let group = owned_group(&state, user_id, group_id).await?;
    let response = build_group_response(&state, group).await?;
    Ok(Json(response))
}

// ⛔ `GET /split-groups/:id/preview` WAS HERE AND IS DELETED.
//
// It existed so the UI could display the shares without computing them, under the
// 2026-12-08 instruction that all calculation happened on the backend. The owner reversed
// that on 2026-12-12: the frontend calculates and the backend validates. The client has the
// rule now, so there is nothing to ask the server for and no cache to go stale.

/// Rename a split group
/// PUT /split-groups/:id
pub async fn update(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(group_id): Path<Uuid>,
    Json(request): Json<UpdateSplitGroupRequest>,
) -> Result<Json<SplitGroupResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Updating split group {} for user {}", group_id, user_id);

    // Same as create: trim first, because a whitespace-only name satisfies a
    // character-count validator and then stores as empty.
    let new_name = match request.name {
        Some(ref name) => {
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() || trimmed.chars().count() > 100 {
                return Err(ApiError::Validation(
                    "Name must be between 1 and 100 characters".to_string(),
                ));
            }
            Some(trimmed)
        }
        None => None,
    };

    owned_group(&state, user_id, group_id).await?;

    let group = match new_name {
        Some(name) => repositories::split_group::rename_group(&state.db, group_id, name).await?,
        None => repositories::split_group::find_by_id(&state.db, group_id).await?,
    };

    let response = build_group_response(&state, group).await?;
    Ok(Json(response))
}

/// Delete a split group
/// DELETE /split-groups/:id
///
/// Members and the provider mapping cascade away. Transactions labelled with the
/// group keep their split rows and simply lose the label: the FK is
/// `ON DELETE SET NULL`, never CASCADE.
pub async fn delete(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(group_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Deleting split group {} for user {}", group_id, user_id);

    owned_group(&state, user_id, group_id).await?;
    repositories::split_group::delete_group(&state.db, group_id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Replace a split group's membership
/// PUT /split-groups/:id/members
///
/// Whole-set replace rather than add-one/remove-one, so an edit cannot be left
/// half-applied. Already-created `transaction_splits` are deliberately untouched:
/// changing who is in a group must not rewrite history that has already synced.
pub async fn set_members(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(group_id): Path<Uuid>,
    Json(request): Json<SetSplitGroupMembersRequest>,
) -> Result<Json<SplitGroupResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!(
        "Setting {} member(s) on split group {} for user {}",
        request.person_ids.len(),
        group_id,
        user_id
    );

    let group = owned_group(&state, user_id, group_id).await?;
    validate_person_ownership(&state, user_id, &request.person_ids).await?;

    repositories::split_group::set_members(&state.db, group_id, request.person_ids).await?;

    let response = build_group_response(&state, group).await?;
    Ok(Json(response))
}

/// Create this group on a provider, with the same members, and link it
/// POST /split-groups/:id/provider-group
pub async fn create_provider_group(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(group_id): Path<Uuid>,
    Json(request): Json<CreateProviderGroupRequest>,
) -> Result<(StatusCode, Json<SplitGroupResponse>), ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!(
        "Creating split group {} on provider {} for user {}",
        group_id,
        request.split_provider_id,
        user_id
    );

    let group = owned_group(&state, user_id, group_id).await?;
    let provider = owned_provider(&state, user_id, request.split_provider_id).await?;
    ensure_active(&provider)?;
    split_sync(&state)?
        .create_provider_group(group_id, provider.id)
        .await?;

    let response = build_group_response(&state, group).await?;
    Ok((StatusCode::CREATED, Json(response)))
}

/// Get a split group's provider mapping
/// GET /split-groups/:id/config
pub async fn get_config(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(group_id): Path<Uuid>,
    Query(query): Query<SplitGroupConfigQuery>,
) -> Result<Json<SplitGroupConfigResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::debug!("Fetching config for split group {}", group_id);

    owned_group(&state, user_id, group_id).await?;

    // The composite UNIQUE(group, provider) allows one mapping per provider. Only
    // Splitwise can be mapped today (SplitPro cannot list its groups), but the endpoint
    // does not rely on that: a second mapping must be named, never picked (#113).
    let config = config_for_request(&state, group_id, &query).await?;

    let provider = repositories::split_provider::find_by_id(&state.db, config.split_provider_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("Provider not found".to_string()))?;

    Ok(Json(SplitGroupConfigResponse::new(
        config,
        provider.provider_type,
    )))
}

/// Map a split group onto a provider group
/// PUT /split-groups/:id/config
///
/// Refuses a provider that cannot list its own groups. Without a group listing the
/// pre-push membership check has nothing to verify against, so the mapping would be
/// accepted here and then block every sync later. Failing at mapping time puts the
/// error where the owner can act on it.
pub async fn set_config(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(group_id): Path<Uuid>,
    Json(request): Json<SetSplitGroupConfigRequest>,
) -> Result<Json<SplitGroupConfigResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!(
        "Mapping split group {} to provider {} for user {}",
        group_id,
        request.split_provider_id,
        user_id
    );

    request
        .validate()
        .map_err(|e| ApiError::Validation(format!("Validation failed: {}", e)))?;

    owned_group(&state, user_id, group_id).await?;

    let provider = owned_provider(&state, user_id, request.split_provider_id).await?;

    // Confirm the group actually exists on that provider before storing a mapping
    // that would otherwise fail at push time.
    let remote = provider_groups_for(&state, &provider).await?;
    if !remote
        .groups
        .iter()
        .any(|group| group.external_group_id == request.external_group_id)
    {
        return Err(ApiError::Validation(format!(
            "No group '{}' exists on that provider",
            request.external_group_id
        )));
    }

    let config = repositories::split_group_config::upsert_config(
        &state.db,
        NewSplitGroupConfig {
            split_group_id: group_id,
            split_provider_id: request.split_provider_id,
            external_group_id: request.external_group_id,
        },
    )
    .await?;

    Ok(Json(SplitGroupConfigResponse::new(
        config,
        provider.provider_type,
    )))
}

/// Remove a split group's provider mapping
/// DELETE /split-groups/:id/config
pub async fn delete_config(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(group_id): Path<Uuid>,
    Query(query): Query<SplitGroupConfigQuery>,
) -> Result<StatusCode, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Removing config for split group {}", group_id);

    owned_group(&state, user_id, group_id).await?;

    // The destructive half: with two mappings this used to unlink whichever sorted first.
    // Now the caller names the provider, or the group must have exactly one mapping, and
    // the repository call deletes that provider's row only (#113).
    let config = config_for_request(&state, group_id, &query).await?;

    repositories::split_group_config::delete_config(&state.db, group_id, config.split_provider_id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Load a provider and confirm it belongs to the caller.
async fn owned_provider(
    state: &AppState,
    user_id: Uuid,
    provider_id: Uuid,
) -> Result<crate::models::SplitProvider, ApiError> {
    let provider = repositories::split_provider::find_by_id(&state.db, provider_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("Provider not found".to_string()))?;
    if provider.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Provider does not belong to user".to_string(),
        ));
    }
    Ok(provider)
}

fn ensure_active(provider: &crate::models::SplitProvider) -> Result<(), ApiError> {
    if provider.is_active {
        return Ok(());
    }
    Err(ApiError::BadRequest(
        "Provider is inactive. Please reconnect.".to_string(),
    ))
}

fn split_sync(state: &AppState) -> Result<&SplitSyncService, ApiError> {
    state
        .split_sync
        .as_ref()
        .ok_or_else(|| ApiError::Configuration("Split sync service not configured".to_string()))
}

struct RemoteGroups {
    groups: Vec<ExternalGroup>,
    /// The user's own id on the provider, when the stored connection has it.
    own_external_id: Option<String>,
}

/// Decrypt a provider's credentials and ask it for its groups.
async fn provider_groups_for(
    state: &AppState,
    provider: &crate::models::SplitProvider,
) -> Result<RemoteGroups, ApiError> {
    ensure_active(provider)?;

    let encrypted = provider
        .credentials
        .get("encrypted")
        .and_then(|value| value.as_str())
        .ok_or_else(|| ApiError::InternalWithMessage("Invalid credentials format".to_string()))?;

    let credentials = utils::decrypt_credentials(encrypted).map_err(|e| {
        ApiError::InternalWithMessage(format!("Failed to decrypt credentials: {}", e))
    })?;

    // The registry the push path uses, so both share its connections (#176).
    let implementation = split_sync(state)?
        .provider(provider.provider_type)
        .ok_or_else(|| {
            ApiError::BadRequest(format!("Unknown provider type: {}", provider.provider_type))
        })?;

    let groups = implementation
        .get_groups(&credentials)
        .await
        .map_err(|e| match e {
            SplitProviderError::NotSupported(_) => ApiError::BadRequest(
                "This provider cannot list its groups, so a split group cannot be \
                 mapped to it."
                    .to_string(),
            ),
            other => ApiError::External(format!("Provider error: {}", other)),
        })?;
    Ok(RemoteGroups {
        groups,
        own_external_id: extract_external_user_id(&credentials),
    })
}

/// Rows of `(external id, id, name)` by their external id.
fn by_external_id(rows: Vec<(String, Uuid, String)>) -> HashMap<String, Vec<NamedRef>> {
    let mut map: HashMap<String, Vec<NamedRef>> = HashMap::new();
    for (external_id, id, name) in rows {
        map.entry(external_id)
            .or_default()
            .push(NamedRef { id, name });
    }
    map
}

/// List the groups that exist on a provider, with the people and split groups linked to
/// them, so one can be picked, imported or compared
/// GET /integrations/providers/:id/groups
pub async fn get_provider_groups(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(provider_id): Path<Uuid>,
) -> Result<impl IntoResponse, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!(
        "Fetching groups from provider {} for user {}",
        provider_id,
        user_id
    );

    let provider = owned_provider(&state, user_id, provider_id).await?;
    let remote = provider_groups_for(&state, &provider).await?;
    let people = by_external_id(
        repositories::person_split_config::list_linked_people(&state.db, provider_id).await?,
    );
    let mut split_groups = by_external_id(
        repositories::split_group_config::list_linked_groups(&state.db, provider_id).await?,
    );

    let responses: Vec<ProviderGroupResponse> = remote
        .groups
        .into_iter()
        .map(|group| ProviderGroupResponse {
            split_groups: split_groups
                .remove(&group.external_group_id)
                .unwrap_or_default(),
            external_group_id: group.external_group_id,
            name: group.name,
            members: group
                .members
                .into_iter()
                .map(|member| ProviderGroupMemberResponse {
                    full_name: member.display_name(),
                    is_you: remote.own_external_id.as_ref() == Some(&member.external_user_id),
                    people: people
                        .get(&member.external_user_id)
                        .cloned()
                        .unwrap_or_default(),
                    external_user_id: member.external_user_id,
                })
                .collect(),
        })
        .collect();

    Ok(Json(responses))
}
