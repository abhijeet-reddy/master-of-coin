//! Split group endpoints.
//!
//! A split group is a named set of people a transaction can be split by, mapped onto
//! a group that already exists on a split provider so the pushed expense lands there
//! instead of in the provider's ungrouped bucket.
//!
//! Layering note: these handlers call repositories directly and there is no
//! `split_group_service.rs`. That matches the people feature, which has no
//! `person_service.rs` either. The only real logic in this feature lives where it is
//! used: share generation in `transaction_service`, pre-push validation in
//! `split_sync_service`.

use axum::{Extension, response::IntoResponse};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use uuid::Uuid;

use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::{
        ProviderGroupMemberResponse, ProviderGroupResponse, SetSplitGroupConfigRequest,
        SetSplitGroupMembersRequest, SplitGroupConfigInfo, SplitGroupConfigResponse,
        SplitGroupMemberResponse, SplitGroupResponse,
        split_group::{CreateSplitGroupRequest, NewSplitGroup, UpdateSplitGroupRequest},
        split_group_config::NewSplitGroupConfig,
    },
    repositories,
    services::split_provider::SplitProviderError,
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

/// Build the full response for one group: members, mapping, and usage count.
async fn build_group_response(
    state: &AppState,
    group: crate::models::SplitGroup,
) -> Result<SplitGroupResponse, ApiError> {
    let group_id = group.id;
    let members = repositories::split_group::list_members(&state.db, group_id).await?;
    let configs = repositories::split_group_config::list_by_group(&state.db, group_id).await?;

    // The first mapping is reported inline. There is at most one per provider, and in
    // practice only Splitwise can be mapped, because SplitPro cannot list its groups.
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
        // Whether this person could actually be pushed to the mapped provider. A
        // missing mapping means a push will be REFUSED, so the UI can warn before
        // the group is picked rather than after the sync fails.
        let has_provider_mapping = match &config {
            Some(config) => {
                repositories::person_split_config::find_by_person_id(&state.db, member.person_id)
                    .await?
                    .map(|person_config| {
                        person_config.split_provider_id == config.split_provider_id
                    })
                    .unwrap_or(false)
            }
            None => false,
        };
        member_responses.push(SplitGroupMemberResponse {
            person_id: member.person_id,
            person_name: person.name,
            has_provider_mapping,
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

/// Confirm every id is a person belonging to the caller.
///
/// Returns a validation error for a duplicate, or `Forbidden` for a person belonging
/// to someone else. Deliberately does NOT echo the offending id back.
async fn validate_person_ownership(
    state: &AppState,
    user_id: Uuid,
    person_ids: &[Uuid],
) -> Result<(), ApiError> {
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

    // Batch the MEMBER lookup. Note this is the only batched part: the loop below
    // still issues a config query and a count query per group, plus one
    // `person_split_config` lookup per member, so the endpoint is 2 + members queries
    // per group. Tracked as #110 rather than fixed here.
    let all_members =
        repositories::split_group::list_members_for_groups(&state.db, group_ids).await?;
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

    let mut responses = Vec::with_capacity(groups.len());
    for group in groups {
        let member_ids = members_by_group.remove(&group.id).unwrap_or_default();
        let configs = repositories::split_group_config::list_by_group(&state.db, group.id).await?;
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

        let mut member_responses = Vec::with_capacity(member_ids.len());
        for person_id in member_ids {
            let has_provider_mapping = match &config {
                Some(config) => {
                    repositories::person_split_config::find_by_person_id(&state.db, person_id)
                        .await?
                        .map(|person_config| {
                            person_config.split_provider_id == config.split_provider_id
                        })
                        .unwrap_or(false)
                }
                None => false,
            };
            member_responses.push(SplitGroupMemberResponse {
                person_id,
                person_name: names
                    .get(&person_id)
                    .cloned()
                    .unwrap_or_else(|| "Unknown".to_string()),
                has_provider_mapping,
            });
        }

        let transaction_count =
            repositories::split_group::count_transactions(&state.db, group.id).await?;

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

/// Server-derived shares for a prospective group split
/// GET /split-groups/:id/preview?amount=-100.00
///
/// Exists because the UI performs no share arithmetic. The owner's instruction is that
/// all calculation happens on the backend and the UI only views it, so the UI needs a
/// way to SHOW what a split will be before the transaction is saved without
/// re-implementing the rule.
///
/// That matters beyond convenience: the client used to carry its own deriver, and two
/// implementations of one rule drifted by a cent on about 1% of ordinary amounts, in
/// the direction that made the payer pay more than a member. Those seeded values were
/// submitted verbatim and stored. Deleting the client deriver removes that class of
/// defect entirely, and this endpoint is what makes the deletion possible rather than
/// a loss of function.
///
/// Reads only. It writes nothing, so it carries none of the partial-write exposure
/// that multi-write service operations do.
pub async fn preview(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(group_id): Path<Uuid>,
    axum::extract::Query(query): axum::extract::Query<
        crate::models::split_group::SplitGroupPreviewQuery,
    >,
) -> Result<Json<crate::models::SplitGroupPreviewResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::debug!(
        "Previewing split group {} at amount {} for user {}",
        group_id,
        query.amount,
        user_id
    );

    owned_group(&state, user_id, group_id).await?;

    let members = repositories::split_group::list_members(&state.db, group_id).await?;

    // Same conversion the create path uses, so the preview cannot disagree with what a
    // save would store: parse through the string form rather than a float cast.
    let amount = bigdecimal::BigDecimal::from_str(&query.amount.to_string())
        .map_err(|_| ApiError::Validation("Invalid amount".to_string()))?;

    // THE one deriver. Not a copy of it, and not a second implementation.
    let shares = crate::services::transaction_service::equal_member_shares(&amount, members.len());

    let mut member_previews = Vec::with_capacity(members.len());
    let mut members_total = bigdecimal::BigDecimal::from(0);
    for (member, share) in members.iter().zip(shares) {
        let person = repositories::person::find_by_id(&state.db, member.person_id).await?;
        members_total += &share;
        member_previews.push(crate::models::SplitGroupPreviewMember {
            person_id: member.person_id,
            person_name: person.name,
            amount: format!("{:.2}", share),
        });
    }

    // The owner's share is the remainder, exactly as it is derived at push time and
    // never stored as a row.
    let payer_amount = amount.abs() - members_total;

    Ok(Json(crate::models::SplitGroupPreviewResponse {
        split_group_id: group_id,
        split_ways: members.len() as i64 + 1,
        members: member_previews,
        payer_amount: format!("{:.2}", payer_amount),
    }))
}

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

/// Get a split group's provider mapping
/// GET /split-groups/:id/config
pub async fn get_config(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(group_id): Path<Uuid>,
) -> Result<Json<SplitGroupConfigResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::debug!("Fetching config for split group {}", group_id);

    owned_group(&state, user_id, group_id).await?;

    let configs = repositories::split_group_config::list_by_group(&state.db, group_id).await?;

    // ⛔ REFUSE RATHER THAN PICK. `list_by_group` orders by (created_at, id), so taking
    // `.next()` on a group mapped to BOTH providers returns the OLDEST mapping -- which is
    // deterministic and not the same as correct, since the caller has no way to say which
    // one it meant. The composite UNIQUE(group, provider) was widened specifically to allow
    // two mappings, so this is reachable by design even though it is not reachable today
    // (a SplitPro mapping cannot be created through the API: `get_groups` returns
    // NotSupported, so there is nothing to map onto).
    //
    // When it becomes reachable the fix is a `provider_id` parameter on this endpoint. A
    // refusal is what should stand until then: it has no effect on any current caller and
    // it cannot misreport which provider a group is linked to.
    if configs.len() > 1 {
        return Err(ApiError::Validation(
            "This group is mapped on more than one provider, so there is no single config              to return. Ask for the provider's mapping explicitly."
                .to_string(),
        ));
    }

    let config = configs
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::NotFound("Split group config not found".to_string()))?;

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

    let provider = repositories::split_provider::find_by_id(&state.db, request.split_provider_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("Provider not found".to_string()))?;
    if provider.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Provider does not belong to user".to_string(),
        ));
    }

    // Confirm the group actually exists on that provider before storing a mapping
    // that would otherwise fail at push time.
    let groups = provider_groups_for(&provider).await?;
    if !groups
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
) -> Result<StatusCode, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Removing config for split group {}", group_id);

    owned_group(&state, user_id, group_id).await?;

    let configs = repositories::split_group_config::list_by_group(&state.db, group_id).await?;

    // ⛔ THE DESTRUCTIVE HALF OF THE SAME AMBIGUITY, AND THE REASON IT MATTERS MORE HERE.
    // `.next()` unlinked the OLDEST mapping, so on a dual-mapped group "unlink" would
    // silently detach the provider the caller was not looking at -- and under
    // `PRINCIPLES.md` principle 1 an unlink is a change the other members can see.
    // See `get_config` above for why this is unreachable today and what the real fix is.
    if configs.len() > 1 {
        return Err(ApiError::Validation(
            "This group is mapped on more than one provider, so it is not clear which              mapping to remove. Name the provider explicitly."
                .to_string(),
        ));
    }

    let config = configs
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::NotFound("Split group config not found".to_string()))?;

    repositories::split_group_config::delete_config(&state.db, group_id, config.split_provider_id)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Decrypt a provider's credentials and ask it for its groups.
async fn provider_groups_for(
    provider: &crate::models::SplitProvider,
) -> Result<Vec<crate::services::split_provider::ExternalGroup>, ApiError> {
    if !provider.is_active {
        return Err(ApiError::BadRequest(
            "Provider is inactive. Please reconnect.".to_string(),
        ));
    }

    let encrypted = provider
        .credentials
        .get("encrypted")
        .and_then(|value| value.as_str())
        .ok_or_else(|| ApiError::InternalWithMessage("Invalid credentials format".to_string()))?;

    let credentials = utils::decrypt_credentials(encrypted).map_err(|e| {
        ApiError::InternalWithMessage(format!("Failed to decrypt credentials: {}", e))
    })?;

    // Built here rather than taken from AppState, which carries no provider registry.
    // The same shape as the sibling `/friends` endpoint, which reaches the provider
    // from the handler too. The pre-push validation that actually guards correctness
    // runs inside `SplitSyncService`, which DOES have a stub seam
    // (`SplitSyncService::with_providers`), so the testable path is the one that
    // matters.
    let providers = crate::services::split_provider::all_providers();
    let implementation = providers.get(&provider.provider_type).ok_or_else(|| {
        ApiError::BadRequest(format!("Unknown provider type: {}", provider.provider_type))
    })?;

    implementation
        .get_groups(&credentials)
        .await
        .map_err(|e| match e {
            SplitProviderError::NotSupported(_) => ApiError::BadRequest(
                "This provider cannot list its groups, so a split group cannot be \
                 mapped to it."
                    .to_string(),
            ),
            other => ApiError::External(format!("Provider error: {}", other)),
        })
}

/// List the groups that exist on a provider, so a mapping can be picked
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

    let provider = repositories::split_provider::find_by_id(&state.db, provider_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("Provider not found".to_string()))?;
    if provider.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Provider does not belong to user".to_string(),
        ));
    }

    let groups = provider_groups_for(&provider).await?;

    let responses: Vec<ProviderGroupResponse> = groups
        .into_iter()
        .map(|group| ProviderGroupResponse {
            external_group_id: group.external_group_id,
            name: group.name,
            members: group
                .members
                .into_iter()
                .map(|member| ProviderGroupMemberResponse {
                    full_name: format!("{} {}", member.first_name, member.last_name)
                        .trim()
                        .to_string(),
                    external_user_id: member.external_user_id,
                })
                .collect(),
        })
        .collect();

    Ok(Json(responses))
}
