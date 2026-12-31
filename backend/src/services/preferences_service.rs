use std::collections::HashMap;

use diesel::prelude::*;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::{
        account::Account,
        user_preferences::{
            DATE_FORMATS, DEFAULT_CURRENCY, NUMBER_LOCALES, NewUserPreferences,
            UpdateUserPreferencesRequest, UserPreferencesResponse, WEEK_STARTS,
        },
    },
    repositories,
    schema::accounts,
    types::{AccountType, CurrencyCode},
};

/// GET /preferences: the stored row or the defaults, plus the default accounts.
pub async fn get_preferences(
    pool: &DbPool,
    user_id: Uuid,
) -> Result<UserPreferencesResponse, ApiError> {
    let prefs = repositories::user_preferences::get_or_default(pool, user_id).await?;
    with_default_accounts(pool, user_id, prefs).await
}

async fn with_default_accounts(
    pool: &DbPool,
    user_id: Uuid,
    prefs: UserPreferencesResponse,
) -> Result<UserPreferencesResponse, ApiError> {
    let defaults = repositories::user_preferences::default_accounts(pool, user_id).await?;
    Ok(UserPreferencesResponse {
        default_accounts: Some(defaults.into_iter().map(|(c, a)| (c, a.id)).collect()),
        ..prefs
    })
}

/// The account the user chose for this currency, if it can still be used.
pub async fn default_account_for(
    pool: &DbPool,
    user_id: Uuid,
    currency: CurrencyCode,
) -> Result<Option<Account>, ApiError> {
    Ok(
        repositories::user_preferences::default_accounts(pool, user_id)
            .await?
            .remove(&currency),
    )
}

/// Refuse a default account the app could never use for that currency. An account of
/// another user is answered exactly like one that doesn't exist.
fn check_default_accounts(
    conn: &mut PgConnection,
    user_id: Uuid,
    wanted: &HashMap<CurrencyCode, Uuid>,
) -> Result<(), ApiError> {
    let owned: HashMap<Uuid, Account> = accounts::table
        .filter(accounts::user_id.eq(user_id))
        .filter(accounts::id.eq_any(wanted.values().copied().collect::<Vec<_>>()))
        .load::<Account>(conn)?
        .into_iter()
        .map(|a| (a.id, a))
        .collect();

    for currency in CurrencyCode::ALL {
        let Some(id) = wanted.get(&currency) else {
            continue;
        };
        let code = currency.as_str();
        let problem = match owned.get(id) {
            None => "was not found",
            Some(a) if a.account_type == AccountType::Debt => "is a debt account",
            Some(a) if a.archived_at.is_some() => "is archived",
            Some(a) if a.currency != currency => "uses another currency",
            Some(_) => continue,
        };
        return Err(ApiError::Validation(format!(
            "The default account for {code} {problem}"
        )));
    }
    Ok(())
}

/// PUT /preferences: validate, merge onto current values, upsert.
pub async fn update_preferences(
    pool: &DbPool,
    user_id: Uuid,
    request: UpdateUserPreferencesRequest,
) -> Result<UserPreferencesResponse, ApiError> {
    if let Some(f) = &request.date_format
        && !DATE_FORMATS.contains(&f.as_str())
    {
        return Err(ApiError::Validation(format!(
            "date_format must be one of {}",
            DATE_FORMATS.join(", ")
        )));
    }
    if let Some(l) = &request.number_locale
        && !NUMBER_LOCALES.contains(&l.as_str())
    {
        return Err(ApiError::Validation(format!(
            "number_locale must be one of {}",
            NUMBER_LOCALES.join(", ")
        )));
    }
    if let Some(w) = request.week_start
        && !WEEK_STARTS.contains(&w)
    {
        return Err(ApiError::Validation(
            "week_start must be 1 (Monday) or 7 (Sunday)".to_string(),
        ));
    }

    let current = repositories::user_preferences::get_or_default(pool, user_id).await?;
    let merged = NewUserPreferences {
        user_id,
        default_currency: request.default_currency.unwrap_or(current.default_currency),
        date_format: request.date_format.unwrap_or(current.date_format),
        number_locale: request.number_locale.unwrap_or(current.number_locale),
        week_start: request.week_start.unwrap_or(current.week_start),
    };
    let default_accounts = request.default_accounts;
    let saved = repositories::in_transaction(pool, "save_preferences", move |conn| {
        // The upsert locks the user's row, so two saves replace the default accounts in turn.
        let saved = repositories::user_preferences::upsert_conn(conn, &merged)?;
        if let Some(wanted) = &default_accounts {
            check_default_accounts(conn, user_id, wanted)?;
            repositories::user_preferences::replace_default_accounts_conn(conn, user_id, wanted)?;
        }
        Ok(saved)
    })
    .await?;

    tracing::info!("Saved preferences for user {}", user_id);
    with_default_accounts(pool, user_id, saved.into()).await
}

/// The currency server-side totals convert into: the user's default currency,
/// falling back to EUR when preferences are missing or cannot be read.
pub async fn user_primary_currency(pool: &DbPool, user_id: Uuid) -> CurrencyCode {
    match repositories::user_preferences::find(pool, user_id).await {
        Ok(Some(p)) => p.default_currency,
        Ok(None) => DEFAULT_CURRENCY,
        Err(e) => {
            tracing::warn!(
                "Falling back to EUR: could not read preferences for user {}: {:?}",
                user_id,
                e
            );
            DEFAULT_CURRENCY
        }
    }
}

/// The currency a request asks its totals in, or the user's default when it names none.
pub async fn currency_or_default(
    pool: &DbPool,
    user_id: Uuid,
    asked: Option<CurrencyCode>,
) -> CurrencyCode {
    match asked {
        Some(currency) => currency,
        None => user_primary_currency(pool, user_id).await,
    }
}

/// The user's week start as a chrono weekday (Monday unless they chose Sunday).
pub async fn user_week_start(pool: &DbPool, user_id: Uuid) -> chrono::Weekday {
    match repositories::user_preferences::find(pool, user_id).await {
        Ok(Some(p)) if p.week_start == 7 => chrono::Weekday::Sun,
        _ => chrono::Weekday::Mon,
    }
}

/// Currency and week start in one read, for services that need both.
pub async fn user_settings(pool: &DbPool, user_id: Uuid) -> (CurrencyCode, chrono::Weekday) {
    match repositories::user_preferences::find(pool, user_id).await {
        Ok(Some(p)) => (
            p.default_currency,
            if p.week_start == 7 {
                chrono::Weekday::Sun
            } else {
                chrono::Weekday::Mon
            },
        ),
        Ok(None) => (DEFAULT_CURRENCY, chrono::Weekday::Mon),
        Err(e) => {
            tracing::warn!("Using default settings for user {}: {:?}", user_id, e);
            (DEFAULT_CURRENCY, chrono::Weekday::Mon)
        }
    }
}
