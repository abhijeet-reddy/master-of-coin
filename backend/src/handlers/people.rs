use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::{
        BalanceCheck, CreatePersonRequest, NewPerson, NewPersonSplitConfig, PersonResponse,
        PersonSplitConfigInfo, PersonSplitConfigResponse, SetPersonSplitConfigRequest,
        UpdatePerson, UpdatePersonRequest,
    },
    repositories, services,
};
use axum::{
    Json,
    extract::{Extension, Path, State},
    http::StatusCode,
};
use validator::Validate;

/// List all people for the authenticated user
/// GET /people
pub async fn list(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
) -> Result<Json<Vec<PersonResponse>>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Listing people for user {}", user_id);

    let people = repositories::person::list_by_user(&state.db, user_id).await?;

    // One query each for the links and the debts of everyone, no N+1
    let person_ids: Vec<Uuid> = people.iter().map(|p| p.id).collect();
    let mut split_configs = split_configs_by_person(&state, person_ids.clone()).await?;
    let mut balances = services::debt_service::balances_by_person(&state.db, person_ids).await?;

    let responses: Vec<PersonResponse> = people
        .into_iter()
        .map(|p| {
            let person_id = p.id;
            let mut response: PersonResponse = p.into();
            let balance = balances.remove(&person_id).unwrap_or_default();
            response.debts = Some(balance.debts);
            response.transaction_count = balance.transaction_count;
            response.split_config = split_configs.remove(&person_id);
            response
        })
        .collect();

    Ok(Json(responses))
}

/// Each person's split provider mapping, for the people who have one (2 queries, no N+1).
///
/// The split editor reads this to warn before a save about a person with no mapping,
/// whose split row makes the sync refuse the whole transaction (#147).
async fn split_configs_by_person(
    state: &AppState,
    person_ids: Vec<Uuid>,
) -> Result<HashMap<Uuid, PersonSplitConfigInfo>, ApiError> {
    let configs =
        repositories::person_split_config::find_by_person_ids(&state.db, person_ids).await?;

    let provider_ids: HashSet<Uuid> = configs.iter().map(|c| c.split_provider_id).collect();
    let provider_types: HashMap<Uuid, _> =
        repositories::split_provider::find_by_ids(&state.db, provider_ids.into_iter().collect())
            .await?
            .into_iter()
            .map(|provider| (provider.id, provider.provider_type))
            .collect();

    Ok(configs
        .into_iter()
        .filter_map(|config| {
            let provider_type = *provider_types.get(&config.split_provider_id)?;
            Some((
                config.person_id,
                PersonSplitConfigInfo {
                    split_provider_id: config.split_provider_id,
                    provider_type,
                    external_user_id: config.external_user_id,
                },
            ))
        })
        .collect())
}

/// Create a new person
/// POST /people
pub async fn create(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<CreatePersonRequest>,
) -> Result<(StatusCode, Json<PersonResponse>), ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Creating person for user {}", user_id);

    // Validate request
    request
        .validate()
        .map_err(|e| ApiError::Validation(format!("Validation failed: {}", e)))?;

    let new_person = NewPerson {
        user_id,
        name: request.name,
        email: request.email,
        phone: request.phone,
        notes: request.notes,
    };

    let person = repositories::person::create_person(&state.db, user_id, new_person).await?;

    let response = person.into();

    Ok((StatusCode::CREATED, Json(response)))
}

/// Get a single person by ID
/// GET /people/:id
pub async fn get(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<PersonResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::debug!("Fetching person {} for user {}", id, user_id);

    let person = repositories::person::find_by_id(&state.db, id).await?;

    // Verify ownership
    if person.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Person does not belong to user".to_string(),
        ));
    }

    let balance = services::debt_service::balance_with(&state.db, id).await?;

    let mut response: PersonResponse = person.into();
    response.debts = Some(balance.debts);
    response.transaction_count = balance.transaction_count;

    Ok(Json(response))
}

/// Update a person
/// PUT /people/:id
pub async fn update(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
    Json(request): Json<UpdatePersonRequest>,
) -> Result<Json<PersonResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Updating person {} for user {}", id, user_id);

    // Validate request (manual validation for double-Option fields)
    request
        .validate_fields()
        .map_err(|e| ApiError::Validation(format!("Validation failed: {}", e)))?;

    // Verify ownership
    let person = repositories::person::find_by_id(&state.db, id).await?;
    if person.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Person does not belong to user".to_string(),
        ));
    }

    let updates = UpdatePerson {
        name: request.name,
        email: request.email,
        phone: request.phone,
        notes: request.notes,
    };

    let updated_person = repositories::person::update_person(&state.db, id, updates).await?;

    let response = updated_person.into();

    Ok(Json(response))
}

/// Delete a person
/// DELETE /people/:id
pub async fn delete(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Deleting person {} for user {}", id, user_id);

    // Verify ownership
    let person = repositories::person::find_by_id(&state.db, id).await?;
    if person.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Person does not belong to user".to_string(),
        ));
    }

    repositories::person::delete_person(&state.db, id).await?;

    Ok(StatusCode::NO_CONTENT)
}

/// Get the debt with a specific person, per currency
/// GET /people/:id/debts
pub async fn get_debts(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<services::debt_service::PersonDebts>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::debug!("Fetching debts for person {} and user {}", id, user_id);

    // Verify ownership
    let person = repositories::person::find_by_id(&state.db, id).await?;
    if person.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Person does not belong to user".to_string(),
        ));
    }

    let balance = services::debt_service::balance_with(&state.db, id).await?;

    Ok(Json(services::debt_service::PersonDebts {
        person_id: id,
        person_name: person.name,
        debts: balance.debts,
    }))
}

/// Compare every linked person's balance with the provider they are linked on
/// GET /people/balance-checks
///
/// Says whether the two sides differ, not why; that is `GET /people/:id/balance-check`.
pub async fn list_balance_checks(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
) -> Result<Json<Vec<BalanceCheck>>, ApiError> {
    let user_id = auth_context.user_id();
    services::balance_check_service::check_everyone(&state.db, split_sync(&state)?, user_id)
        .await
        .map(Json)
}

/// Compare one person's balance with the provider they are linked on, and explain what differs
/// GET /people/:id/balance-check
///
/// 404 when the person is not linked. A provider that can't be reached is not an error: the
/// answer then says that its balance is not available.
pub async fn get_balance_check(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(id): Path<Uuid>,
) -> Result<Json<BalanceCheck>, ApiError> {
    let user_id = auth_context.user_id();
    services::balance_check_service::check_person(
        &state.db,
        split_sync(&state)?,
        user_id,
        id,
        state.config.splitpro_public_url.as_deref(),
    )
    .await
    .map(Json)
}

/// Set or update split provider configuration for a person
/// PUT /people/:id/split-config
pub async fn set_split_config(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(person_id): Path<Uuid>,
    Json(request): Json<SetPersonSplitConfigRequest>,
) -> Result<Json<PersonSplitConfigResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!(
        "Setting split config for person {} by user {}",
        person_id,
        user_id
    );

    // Validate request
    request
        .validate()
        .map_err(|e| ApiError::Validation(format!("Validation failed: {}", e)))?;

    // Verify person ownership
    let person = repositories::person::find_by_id(&state.db, person_id).await?;
    if person.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Person does not belong to user".to_string(),
        ));
    }

    // Verify provider exists and belongs to user
    let provider = repositories::split_provider::find_by_id(&state.db, request.split_provider_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("Split provider not found".to_string()))?;

    if provider.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Split provider does not belong to user".to_string(),
        ));
    }

    // Create or update config
    let new_config = NewPersonSplitConfig {
        person_id,
        split_provider_id: request.split_provider_id,
        external_user_id: request.external_user_id,
    };

    let config = repositories::person_split_config::upsert_config(&state.db, new_config).await?;

    // Build response with provider type
    let mut response = PersonSplitConfigResponse::from(config);
    response.provider_type = provider.provider_type;

    Ok(Json(response))
}

/// Get split provider configuration for a person
/// GET /people/:id/split-config
pub async fn get_split_config(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(person_id): Path<Uuid>,
) -> Result<Json<PersonSplitConfigResponse>, ApiError> {
    let user_id = auth_context.user_id();
    tracing::debug!("Fetching split config for person {}", person_id);

    // Verify person ownership
    let person = repositories::person::find_by_id(&state.db, person_id).await?;
    if person.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Person does not belong to user".to_string(),
        ));
    }

    // Get config
    let config = repositories::person_split_config::find_by_person_id(&state.db, person_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("Split config not found".to_string()))?;

    // Get provider to include type in response
    let provider = repositories::split_provider::find_by_id(&state.db, config.split_provider_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("Split provider not found".to_string()))?;

    let mut response = PersonSplitConfigResponse::from(config);
    response.provider_type = provider.provider_type;

    Ok(Json(response))
}

/// Delete split provider configuration for a person
/// DELETE /people/:id/split-config
pub async fn delete_split_config(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(person_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let user_id = auth_context.user_id();
    tracing::info!("Deleting split config for person {}", person_id);

    // Verify person ownership
    let person = repositories::person::find_by_id(&state.db, person_id).await?;
    if person.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Person does not belong to user".to_string(),
        ));
    }

    repositories::person_split_config::delete_config(&state.db, person_id).await?;

    Ok(StatusCode::NO_CONTENT)
}

// --- Private helpers ---

fn split_sync(
    state: &AppState,
) -> Result<&services::split_sync_service::SplitSyncService, ApiError> {
    state
        .split_sync
        .as_ref()
        .ok_or_else(|| ApiError::InternalWithMessage("Split sync is not set up".to_string()))
}
