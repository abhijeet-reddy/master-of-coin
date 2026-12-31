//! The Zerodha connection of a user, and the state of the accounts that use it (#425).
//!
//! The connection is deleted by a database trigger once no account uses it.

use chrono::{DateTime, Utc};
use diesel::prelude::*;
use uuid::Uuid;

use crate::errors::ApiError;
use crate::models::account::Account;
use crate::models::investment_provider::InvestmentProviderRecord;
use crate::models::zerodha::ZerodhaConnection;
use crate::schema::{accounts, investment_providers, zerodha_connections};
use crate::types::InvestmentProviderType;

pub fn find_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<Option<ZerodhaConnection>, ApiError> {
    Ok(zerodha_connections::table
        .find(user_id)
        .select(ZerodhaConnection::as_select())
        .first(conn)
        .optional()?)
}

/// Keep an API key until the user has signed in with it.
pub fn set_new_app_key_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    encrypted: &str,
) -> Result<(), ApiError> {
    diesel::insert_into(zerodha_connections::table)
        .values((
            zerodha_connections::user_id.eq(user_id),
            zerodha_connections::new_app_key.eq(encrypted),
        ))
        .on_conflict(zerodha_connections::user_id)
        .do_update()
        .set((
            zerodha_connections::new_app_key.eq(encrypted),
            zerodha_connections::updated_at.eq(Utc::now()),
        ))
        .execute(conn)?;
    Ok(())
}

/// Store the session of a sign-in, and the key it was made with.
pub fn set_session_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    app_key: &str,
    session: &str,
    ends_at: DateTime<Utc>,
    client_id: &str,
) -> Result<(), ApiError> {
    diesel::update(zerodha_connections::table.find(user_id))
        .set((
            zerodha_connections::app_key.eq(app_key),
            zerodha_connections::new_app_key.eq(None::<String>),
            zerodha_connections::session.eq(session),
            zerodha_connections::session_ends_at.eq(ends_at),
            zerodha_connections::client_id.eq(client_id),
            zerodha_connections::updated_at.eq(Utc::now()),
        ))
        .execute(conn)?;
    Ok(())
}

/// Forget a session Zerodha no longer accepts, unless a newer one took its place.
pub fn clear_session_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    session: &str,
) -> Result<(), ApiError> {
    diesel::update(
        zerodha_connections::table
            .find(user_id)
            .filter(zerodha_connections::session.eq(session)),
    )
    .set((
        zerodha_connections::session.eq(None::<String>),
        zerodha_connections::session_ends_at.eq(None::<DateTime<Utc>>),
        zerodha_connections::updated_at.eq(Utc::now()),
    ))
    .execute(conn)?;
    Ok(())
}

/// The user's accounts that follow Zerodha, oldest connection first. Archived accounts
/// never sync, so they are left out.
pub fn linked_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<Vec<(InvestmentProviderRecord, Account)>, ApiError> {
    Ok(investment_providers::table
        .inner_join(accounts::table)
        .filter(investment_providers::user_id.eq(user_id))
        .filter(investment_providers::provider_type.eq(InvestmentProviderType::Zerodha))
        .filter(investment_providers::is_active.eq(true))
        .filter(accounts::archived_at.is_null())
        .order((investment_providers::created_at, investment_providers::id))
        .load(conn)?)
}

/// Record that an account's units were read, and what was left out. False when the account
/// was disconnected in the meantime.
pub fn mark_read_conn(
    conn: &mut PgConnection,
    link_id: Uuid,
    problem: Option<&str>,
) -> Result<bool, ApiError> {
    let updated = diesel::update(investment_providers::table.find(link_id))
        .set((
            investment_providers::units_read_at.eq(Utc::now()),
            investment_providers::read_problem.eq(problem),
        ))
        .execute(conn)?;
    Ok(updated == 1)
}

/// Record why an account's units could not be read. They stay as they were.
pub fn mark_problem_conn(
    conn: &mut PgConnection,
    link_id: Uuid,
    problem: &str,
) -> Result<(), ApiError> {
    diesel::update(investment_providers::table.find(link_id))
        .set(investment_providers::read_problem.eq(problem))
        .execute(conn)?;
    Ok(())
}
