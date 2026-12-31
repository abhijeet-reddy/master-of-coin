//! Analytics for charts and dashboard panels: net worth now and over time,
//! monthly income and spend, daily spend, and this month's spend by category.
//! Totals are in the user's default currency, or the one named by `currency`.

use axum::{
    Json,
    extract::{Extension, Query, State},
};
use chrono::{Months, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::Deserialize;

use crate::{
    AppState,
    auth::context::AuthContext,
    errors::ApiError,
    services::{
        analytics_service::{
            self, CategorySpend, HistoryInterval, MonthlyPoint, NetWorthPoint, NetWorthTotal,
            SpendingTrendPoint,
        },
        preferences_service::currency_or_default,
    },
    types::CurrencyCode,
};

#[derive(Debug, Deserialize)]
pub struct NetWorthQuery {
    /// Currency to convert into. Default: the user's default currency.
    pub currency: Option<CurrencyCode>,
}

#[derive(Debug, Deserialize)]
pub struct NetWorthHistoryQuery {
    /// Default: 12 months before `to`.
    pub from: Option<NaiveDate>,
    /// Default: today (UTC).
    pub to: Option<NaiveDate>,
    #[serde(default)]
    pub interval: HistoryInterval,
    /// Currency to convert into. Default: the user's default currency.
    pub currency: Option<CurrencyCode>,
}

#[derive(Debug, Deserialize)]
pub struct MonthlyQuery {
    /// Default 12, max 120.
    pub months: Option<u32>,
    /// Currency to convert into. Default: the user's default currency.
    pub currency: Option<CurrencyCode>,
}

#[derive(Debug, Deserialize)]
pub struct SpendingTrendQuery {
    /// Default: 29 days before `to` (a 30-day window).
    pub from: Option<NaiveDate>,
    /// Default: today (UTC).
    pub to: Option<NaiveDate>,
    /// Currency to convert into. Default: the user's default currency.
    pub currency: Option<CurrencyCode>,
}

#[derive(Debug, Deserialize)]
pub struct CategoryBreakdownQuery {
    /// IANA time zone (e.g. `Europe/Dublin`) that defines the current
    /// calendar month. Default: UTC.
    pub tz: Option<String>,
    /// Currency to convert into. Default: the user's default currency.
    pub currency: Option<CurrencyCode>,
}

/// The time zone named by a `tz` parameter; UTC when absent, 422 when unknown.
pub(super) fn parse_tz(name: Option<&str>) -> Result<Tz, ApiError> {
    match name {
        None => Ok(Tz::UTC),
        Some(name) => name
            .parse::<Tz>()
            .map_err(|_| ApiError::Validation(format!("Unknown time zone: {}", name))),
    }
}

/// GET /analytics/net-worth?currency=GBP
pub async fn net_worth(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Query(query): Query<NetWorthQuery>,
) -> Result<Json<NetWorthTotal>, ApiError> {
    let total = analytics_service::get_net_worth_total(
        &state.db,
        auth.user_id(),
        currency_or_default(&state.db, auth.user_id(), query.currency).await,
        &*state.exchange_rate_provider,
    )
    .await?;
    Ok(Json(total))
}

/// GET /analytics/category-breakdown?tz=Europe/Dublin
pub async fn category_breakdown(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Query(query): Query<CategoryBreakdownQuery>,
) -> Result<Json<CategorySpend>, ApiError> {
    let spend = analytics_service::get_category_spend(
        &state.db,
        auth.user_id(),
        Utc::now(),
        parse_tz(query.tz.as_deref())?,
        currency_or_default(&state.db, auth.user_id(), query.currency).await,
        &*state.exchange_rate_provider,
    )
    .await?;
    Ok(Json(spend))
}

/// GET /analytics/net-worth-history?from&to&interval=month|week
pub async fn net_worth_history(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Query(query): Query<NetWorthHistoryQuery>,
) -> Result<Json<Vec<NetWorthPoint>>, ApiError> {
    let to = query.to.unwrap_or_else(|| Utc::now().date_naive());
    let from = match query.from {
        Some(from) => from,
        None => to
            .checked_sub_months(Months::new(12))
            .ok_or_else(|| ApiError::Validation("to is out of range".into()))?,
    };
    let series = analytics_service::get_net_worth_history(
        &state.db,
        auth.user_id(),
        from,
        to,
        query.interval,
        currency_or_default(&state.db, auth.user_id(), query.currency).await,
        &*state.exchange_rate_provider,
    )
    .await?;
    Ok(Json(series))
}

/// GET /analytics/monthly?months=12
pub async fn monthly(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Query(query): Query<MonthlyQuery>,
) -> Result<Json<Vec<MonthlyPoint>>, ApiError> {
    let series = analytics_service::get_monthly(
        &state.db,
        auth.user_id(),
        query.months.unwrap_or(12),
        Utc::now().date_naive(),
        currency_or_default(&state.db, auth.user_id(), query.currency).await,
        &*state.exchange_rate_provider,
    )
    .await?;
    Ok(Json(series))
}

/// GET /analytics/spending-trend?from&to
pub async fn spending_trend(
    State(state): State<AppState>,
    Extension(auth): Extension<AuthContext>,
    Query(query): Query<SpendingTrendQuery>,
) -> Result<Json<Vec<SpendingTrendPoint>>, ApiError> {
    let to = query.to.unwrap_or_else(|| Utc::now().date_naive());
    let from = match query.from {
        Some(from) => from,
        None => to
            .checked_sub_days(chrono::Days::new(29))
            .ok_or_else(|| ApiError::Validation("to is out of range".into()))?,
    };
    let series = analytics_service::get_spending_trend(
        &state.db,
        auth.user_id(),
        from,
        to,
        currency_or_default(&state.db, auth.user_id(), query.currency).await,
        &*state.exchange_rate_provider,
    )
    .await?;
    Ok(Json(series))
}
