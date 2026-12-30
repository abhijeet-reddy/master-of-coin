use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    models::{ExchangeRateQuery, ExchangeRateResponse, RatesIntoQuery, RatesIntoResponse},
    services::{exchange_rate_service::rates_into, preferences_service},
    types::CurrencyCode,
};
use axum::{
    Json,
    extract::{Extension, Query, State},
};
use bigdecimal::BigDecimal;
use std::collections::HashMap;

/// Get exchange rates with configurable base currency
/// GET /exchange-rates?base=EUR
///
/// Returns current exchange rates for all supported currencies.
/// Uses the shared exchange rate provider from AppState (cached for 24 hours in production).
///
/// # Query Parameters
///
/// * `base` - Optional base currency code (defaults to the user's default currency)
///
/// # Returns
///
/// * `ExchangeRateResponse` - Exchange rates for all supported currencies
///
/// # Errors
///
/// * `ApiError::Internal` - If exchange rate provider fails
pub async fn get_exchange_rates(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Query(query): Query<ExchangeRateQuery>,
) -> Result<Json<ExchangeRateResponse>, ApiError> {
    let user_id = auth_context.user_id();
    let base_currency = match query.base {
        Some(base) => base,
        None => preferences_service::user_primary_currency(&state.db, user_id).await,
    };

    tracing::info!(
        "Fetching exchange rates for user {} with base currency {}",
        user_id,
        base_currency.as_str()
    );

    // Use shared provider from AppState
    let rates: HashMap<CurrencyCode, BigDecimal> = state
        .exchange_rate_provider
        .get_exchange_rates(base_currency)
        .await?;

    // Convert to response format
    let conversion_rates: HashMap<String, String> = rates
        .into_iter()
        .map(|(currency, rate)| (currency.as_str().to_string(), rate.to_string()))
        .collect();

    let response = ExchangeRateResponse {
        result: "success".to_string(),
        base_code: base_currency.as_str().to_string(),
        conversion_rates,
    };

    Ok(Json(response))
}

/// Get the rate from every supported currency into one currency
/// GET /exchange-rates/into?currency=EUR
///
/// Each rate is looked up from the foreign currency directly, as net worth and the
/// accounts summary do, so a client that multiplies by it gets the server's figure.
/// Inverting `GET /exchange-rates` does not: the rate service rounds each table
/// separately (#297).
///
/// # Errors
///
/// * `ApiError::Internal` - If no rate at all is available. A currency that has none
///   while others do is listed in `missing`.
pub async fn get_rates_into(
    State(state): State<AppState>,
    Extension(auth_context): Extension<AuthContext>,
    Query(query): Query<RatesIntoQuery>,
) -> Result<Json<RatesIntoResponse>, ApiError> {
    let currency = match query.currency {
        Some(currency) => currency,
        None => preferences_service::user_primary_currency(&state.db, auth_context.user_id()).await,
    };
    let foreign = CurrencyCode::ALL.into_iter().filter(|c| *c != currency);
    let rates = rates_into(
        currency,
        foreign.clone().collect(),
        state.exchange_rate_provider.clone(),
    )
    .await;
    if rates.is_empty() {
        return Err(ApiError::Internal);
    }

    Ok(Json(RatesIntoResponse {
        currency,
        missing: foreign.filter(|c| !rates.contains_key(c)).collect(),
        rates: rates
            .into_iter()
            .map(|(from, rate)| (from, rate.to_string()))
            .collect(),
    }))
}
