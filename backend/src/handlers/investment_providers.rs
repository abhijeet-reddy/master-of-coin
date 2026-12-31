use axum::{
    Json,
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    response::Redirect,
};
use uuid::Uuid;
use validator::Validate;

use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::investment_provider::{
        ConnectInvestmentProviderRequest, InvestmentProviderResponse, NewInvestmentProvider,
    },
    models::zerodha::{ZerodhaCallbackQuery, ZerodhaSignInRequest, ZerodhaSignInResponse},
    repositories,
    services::zerodha::ZerodhaService,
    types::{AccountType, InvestmentProviderType, ValueMethod},
    utils::encryption,
};

/// Connect a brokerage provider to an investment account.
///
/// Validates the account is type INVESTMENT, tests the credentials by making
/// a real API call, encrypts them, and stores the provider record. A brokerage account
/// that already feeds another of the user's accounts is refused (#390).
///
/// POST /api/v1/investment-providers
pub async fn connect_provider(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<ConnectInvestmentProviderRequest>,
) -> Result<(StatusCode, Json<InvestmentProviderResponse>), ApiError> {
    let user_id = auth_context.user_id();

    // Validate request
    request.validate().map_err(|e| {
        tracing::warn!("Investment provider validation failed: {}", e);
        ApiError::Validation(e.to_string())
    })?;

    tracing::info!(
        "Connecting investment provider {:?} to account {} for user {}",
        request.provider_type,
        request.account_id,
        user_id
    );

    if request.provider_type == InvestmentProviderType::Zerodha {
        return Err(ApiError::Validation(
            "Zerodha is connected by signing in there.".to_string(),
        ));
    }

    // Verify account exists and belongs to user
    let account = repositories::account::find_by_id(&state.db, request.account_id).await?;

    if account.user_id != user_id {
        return Err(ApiError::Forbidden("Access denied".to_string()));
    }

    // Verify account is type INVESTMENT
    if account.account_type != AccountType::Investment {
        return Err(ApiError::Validation(
            "Only INVESTMENT accounts can have brokerage providers connected".to_string(),
        ));
    }

    let value = repositories::account::account_value(&state.db, account.id).await?;
    if value.method == ValueMethod::Units {
        return Err(ApiError::Validation(
            "This account is valued by its units. Switch it to a value entered by hand before \
             you connect a provider."
                .to_string(),
        ));
    }

    // Check if a provider already exists for this account
    let existing =
        repositories::investment_provider::find_by_account_id(&state.db, request.account_id)
            .await?;

    if existing.is_some() {
        return Err(ApiError::Validation(
            "This account already has a connected provider. Disconnect it first.".to_string(),
        ));
    }

    // Build credentials JSON for the provider
    let environment = request.environment.as_deref().unwrap_or("live");
    let credentials_plain = serde_json::json!({
        "api_key": request.api_key,
        "api_secret": request.api_secret,
        "environment": environment,
    });

    // Test credentials by making a real API call. A rehearsal (#114) leaves it to the real
    // run: it only reads, and the broker allows few calls.
    let mut external_account_ref = None;
    if state.external_writes.rehearsal().is_none() {
        let provider = state
            .investment_providers
            .get(&request.provider_type)
            .ok_or(ApiError::Internal)?;
        let snapshot = provider
            .get_portfolio_value(&credentials_plain)
            .await
            .map_err(|e| {
                tracing::warn!(
                    "Credential validation failed for account {}: {}",
                    request.account_id,
                    e
                );
                ApiError::Validation(format!(
                    "Failed to validate credentials with {}: {}",
                    request.provider_type.label(),
                    e
                ))
            })?;
        external_account_ref = snapshot.external_account_ref;
    }

    tracing::info!(
        "Credentials validated successfully for account {}",
        request.account_id
    );

    // Encrypt credentials
    let encrypted = encryption::encrypt_credentials(&credentials_plain).map_err(|e| {
        tracing::error!("Failed to encrypt credentials: {}", e);
        ApiError::Internal
    })?;

    let credentials_stored = serde_json::json!({
        "encrypted": encrypted,
    });

    // Store the provider
    let new_provider = NewInvestmentProvider {
        user_id,
        account_id: request.account_id,
        provider_type: request.provider_type,
        credentials: credentials_stored,
        is_active: true,
        external_account_ref,
        product: None,
    };

    let provider_record =
        repositories::investment_provider::create(&state.db, new_provider).await?;

    tracing::info!(
        "Connected investment provider {} for account {} (user {})",
        provider_record.id,
        request.account_id,
        user_id
    );

    Ok((
        StatusCode::CREATED,
        Json(InvestmentProviderResponse::from(provider_record)),
    ))
}

/// List all connected investment providers for the current user.
///
/// GET /api/v1/investment-providers
pub async fn list_providers(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
) -> Result<Json<Vec<InvestmentProviderResponse>>, ApiError> {
    let user_id = auth_context.user_id();

    let providers = repositories::investment_provider::list_by_user(&state.db, user_id).await?;

    let signed_in = ZerodhaService::of(&state).signed_in(user_id).await?;
    let responses: Vec<InvestmentProviderResponse> = providers
        .into_iter()
        .map(|p| InvestmentProviderResponse::new(p, signed_in))
        .collect();

    Ok(Json(responses))
}

/// Connect an account to Zerodha, or read its units again. Answers with the address to sign
/// in at, unless today's session still works.
///
/// POST /api/v1/investment-providers/zerodha/sign-in
pub async fn zerodha_sign_in(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Json(request): Json<ZerodhaSignInRequest>,
) -> Result<Json<ZerodhaSignInResponse>, ApiError> {
    let answer = ZerodhaService::of(&state)
        .sign_in(auth_context.user_id(), request)
        .await?;
    Ok(Json(answer))
}

/// Zerodha sends the browser here after a sign-in (PUBLIC: the encrypted `state` says who
/// it is). Always goes on to the web app, which says how it ended.
///
/// GET /api/v1/investment-providers/zerodha/callback
pub async fn zerodha_callback(
    State(state): State<AppState>,
    Query(query): Query<ZerodhaCallbackQuery>,
) -> Redirect {
    let (account_id, outcome) = ZerodhaService::of(&state).finish_sign_in(query).await;
    let page = account_id.map_or("/accounts".to_string(), |id| format!("/accounts/{id}"));
    Redirect::to(&format!("{page}?zerodha={}", outcome.as_str()))
}

/// Disconnect (delete) an investment provider.
///
/// DELETE /api/v1/investment-providers/:id
pub async fn disconnect_provider(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Path(provider_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let user_id = auth_context.user_id();

    // Find the provider and verify ownership
    let provider = repositories::investment_provider::find_by_id(&state.db, provider_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("Investment provider not found".to_string()))?;

    if provider.user_id != user_id {
        return Err(ApiError::NotFound(
            "Investment provider not found".to_string(),
        ));
    }

    repositories::investment_provider::delete(&state.db, provider_id).await?;

    tracing::info!(
        "Disconnected investment provider {} for user {}",
        provider_id,
        user_id
    );

    Ok(StatusCode::NO_CONTENT)
}
