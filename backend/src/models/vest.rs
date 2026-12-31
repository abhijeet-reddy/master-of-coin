//! Units that arrive on a later day (#379). Not part of any balance until received.

use bigdecimal::BigDecimal;
use chrono::{DateTime, NaiveDate, Utc};
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::schema::vests;
use crate::types::{CurrencyCode, VestStatus};
use crate::utils::decimal::{deserialize_money, deserialize_money_opt};

#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = vests)]
#[diesel(check_for_backend(diesel::pg::Pg))]
pub struct Vest {
    pub id: Uuid,
    pub holding_id: Uuid,
    pub grant_name: Option<String>,
    pub day: NaiveDate,
    pub units: BigDecimal,
    pub status: VestStatus,
    pub ask_again_on: Option<NaiveDate>,
    pub answered_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl Vest {
    /// Whether the user should be asked about it on `today`.
    pub fn is_due(&self, today: NaiveDate) -> bool {
        self.status == VestStatus::Scheduled
            && self.day <= today
            && self.ask_again_on.is_none_or(|day| day <= today)
    }
}

#[derive(Debug, Insertable)]
#[diesel(table_name = vests)]
pub struct NewVest {
    pub holding_id: Uuid,
    pub grant_name: Option<String>,
    pub day: NaiveDate,
    pub units: BigDecimal,
}

/// `PUT /holdings/:id/vests`: every vest still to come. One that is left out is removed.
#[derive(Debug, Deserialize)]
pub struct SetVestsRequest {
    pub vests: Vec<VestRequest>,
}

#[derive(Debug, Deserialize)]
pub struct VestRequest {
    /// Absent for a new one.
    #[serde(default)]
    pub id: Option<Uuid>,
    #[serde(default)]
    pub grant_name: Option<String>,
    pub day: NaiveDate,
    #[serde(deserialize_with = "deserialize_money")]
    pub units: BigDecimal,
}

/// `POST /vests/:id/answer`
#[derive(Debug, Deserialize)]
#[serde(tag = "answer")]
pub enum VestAnswer {
    #[serde(rename = "RECEIVED")]
    Received {
        #[serde(deserialize_with = "deserialize_money")]
        units: BigDecimal,
        /// The account's cash now: a new total. Absent leaves it as it is.
        #[serde(default, deserialize_with = "deserialize_money_opt")]
        cash: Option<BigDecimal>,
    },
    #[serde(rename = "NOT_YET")]
    NotYet { ask_again_on: NaiveDate },
    #[serde(rename = "NOT_VESTED")]
    NotVested,
}

/// A vest nobody has answered yet.
#[derive(Debug, Serialize)]
pub struct VestResponse {
    pub id: Uuid,
    pub holding_id: Uuid,
    pub symbol: String,
    pub grant_name: Option<String>,
    pub day: NaiveDate,
    pub units: String,
    pub ask_again_on: Option<NaiveDate>,
    /// Its day has come, so the user is asked how many units arrived.
    pub due: bool,
}

/// `GET /vests/due`: a vest to confirm, with the account it is in.
#[derive(Debug, Serialize)]
pub struct DueVest {
    #[serde(flatten)]
    pub vest: VestResponse,
    pub account_id: Uuid,
    pub account_name: String,
    pub currency: CurrencyCode,
    /// The cash recorded in the account.
    pub cash: String,
}
