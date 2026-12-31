//! Stored market prices, the outcome of the last fetch, and the keys to fetch with (#418).

use chrono::{NaiveDate, Utc};
use diesel::prelude::*;
use uuid::Uuid;

use crate::errors::ApiError;
use crate::models::holding::{MarketPrice, PriceCheck, PriceSourceKey};
use crate::schema::{market_prices, price_checks, price_source_keys};
use crate::types::PriceSourceType;

/// Prices that no source confirmed. A closing price replaces them.
const PROVISIONAL: [PriceSourceType; 3] = [
    PriceSourceType::User,
    PriceSourceType::Zerodha,
    PriceSourceType::Cost,
];

/// Store prices; a day that has one already gets the new one. A real price ends the use of
/// the average cost, whichever day it is for.
pub fn upsert_prices_conn(conn: &mut PgConnection, prices: &[MarketPrice]) -> Result<(), ApiError> {
    use diesel::upsert::excluded;

    diesel::insert_into(market_prices::table)
        .values(prices)
        .on_conflict((
            market_prices::user_id,
            market_prices::symbol,
            market_prices::exchange,
            market_prices::day,
        ))
        .do_update()
        .set((
            market_prices::price.eq(excluded(market_prices::price)),
            market_prices::source.eq(excluded(market_prices::source)),
        ))
        .execute(conn)?;
    // A caller stores the prices of one symbol at a time.
    if let Some(price) = prices.first()
        && price.source != PriceSourceType::Cost
    {
        diesel::delete(market_prices::table)
            .filter(market_prices::user_id.eq(price.user_id))
            .filter(market_prices::symbol.eq(&price.symbol))
            .filter(market_prices::exchange.eq(&price.exchange))
            .filter(market_prices::source.eq(PriceSourceType::Cost))
            .execute(conn)?;
    }
    Ok(())
}

/// The latest stored price of a symbol.
pub fn latest_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    symbol: &str,
    exchange: &str,
) -> Result<Option<MarketPrice>, ApiError> {
    Ok(market_prices::table
        .filter(market_prices::user_id.eq(user_id))
        .filter(market_prices::symbol.eq(symbol))
        .filter(market_prices::exchange.eq(exchange))
        .order(market_prices::day.desc())
        .select(MarketPrice::as_select())
        .first(conn)
        .optional()?)
}

/// The day of the latest closing price that came from a source.
pub fn latest_fetched_day_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    symbol: &str,
    exchange: &str,
) -> Result<Option<NaiveDate>, ApiError> {
    use diesel::dsl::max;

    Ok(market_prices::table
        .filter(market_prices::user_id.eq(user_id))
        .filter(market_prices::symbol.eq(symbol))
        .filter(market_prices::exchange.eq(exchange))
        .filter(market_prices::source.ne_all(PROVISIONAL))
        .select(max(market_prices::day))
        .first(conn)?)
}

/// Remember that a symbol was asked for just now, and what went wrong if anything did.
pub fn record_check_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    symbol: &str,
    exchange: &str,
    error: Option<&str>,
) -> Result<(), ApiError> {
    let check = PriceCheck {
        user_id,
        symbol: symbol.to_string(),
        exchange: exchange.to_string(),
        checked_at: Utc::now(),
        error: error.map(str::to_string),
    };
    diesel::insert_into(price_checks::table)
        .values(&check)
        .on_conflict((
            price_checks::user_id,
            price_checks::symbol,
            price_checks::exchange,
        ))
        .do_update()
        .set((
            price_checks::checked_at.eq(check.checked_at),
            price_checks::error.eq(&check.error),
        ))
        .execute(conn)?;
    Ok(())
}

pub fn list_checks_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<Vec<PriceCheck>, ApiError> {
    Ok(price_checks::table
        .filter(price_checks::user_id.eq(user_id))
        .select(PriceCheck::as_select())
        .load(conn)?)
}

pub fn list_keys_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<Vec<PriceSourceKey>, ApiError> {
    Ok(price_source_keys::table
        .filter(price_source_keys::user_id.eq(user_id))
        .select(PriceSourceKey::as_select())
        .load(conn)?)
}

/// Store a key, replacing the one for the same source.
pub fn set_key_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    source: PriceSourceType,
    encrypted_key: &str,
) -> Result<(), ApiError> {
    diesel::insert_into(price_source_keys::table)
        .values((
            price_source_keys::user_id.eq(user_id),
            price_source_keys::source.eq(source),
            price_source_keys::encrypted_key.eq(encrypted_key),
        ))
        .on_conflict((price_source_keys::user_id, price_source_keys::source))
        .do_update()
        .set((
            price_source_keys::encrypted_key.eq(encrypted_key),
            price_source_keys::created_at.eq(Utc::now()),
        ))
        .execute(conn)?;
    Ok(())
}

/// Returns whether there was a key.
pub fn delete_key_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    source: PriceSourceType,
) -> Result<bool, ApiError> {
    let deleted = diesel::delete(price_source_keys::table.find((user_id, source))).execute(conn)?;
    Ok(deleted > 0)
}
