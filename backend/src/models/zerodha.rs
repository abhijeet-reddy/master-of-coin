//! The one Zerodha connection of a user, and signing in to it (#425).

use chrono::{DateTime, Utc};
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::schema::zerodha_connections;
use crate::types::ZerodhaProduct;

/// `app_key`, `new_app_key` and `session` are encrypted. No `Debug`, so that none of it
/// ends up in a log.
#[derive(Clone, Queryable, Selectable)]
#[diesel(table_name = zerodha_connections)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct ZerodhaConnection {
    pub user_id: Uuid,
    pub app_key: Option<String>,
    pub new_app_key: Option<String>,
    pub session: Option<String>,
    pub session_ends_at: Option<DateTime<Utc>>,
    pub client_id: Option<String>,
}

impl ZerodhaConnection {
    /// The encrypted session, unless its time is up. Zerodha can end it earlier.
    pub fn live_session(&self, now: DateTime<Utc>) -> Option<&str> {
        self.session
            .as_deref()
            .filter(|_| self.session_ends_at.is_some_and(|ends| ends > now))
    }
}

/// `POST /investment-providers/zerodha/sign-in`
#[derive(Deserialize)]
pub struct ZerodhaSignInRequest {
    pub account_id: Uuid,
    /// Needed for an account that isn't connected yet.
    #[serde(default)]
    pub product: Option<ZerodhaProduct>,
    /// Needed the first time; kept after that. Both or neither.
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_secret: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ZerodhaSignInResponse {
    /// Where to send the user. Absent when today's session still worked: the units have
    /// been read then.
    pub login_url: Option<String>,
}

/// What Zerodha adds to the redirect URL. No `Debug`: it holds a token.
#[derive(Deserialize)]
pub struct ZerodhaCallbackQuery {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub request_token: Option<String>,
}
