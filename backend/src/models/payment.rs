//! Payments between the user and other people (#364).

use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::schema::payments;

/// Says that a transaction is a payment. Whose balances it settles is in its splits.
#[derive(Debug, Clone, Queryable, Selectable, Insertable, AsChangeset)]
#[diesel(table_name = payments)]
#[diesel(treat_none_as_null = true)]
pub struct Payment {
    pub transaction_id: Uuid,
    pub person_id: Option<Uuid>,
}

/// `payment` of a transaction, in requests and responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaymentInfo {
    /// Who sent or received the money. They don't have to be in the splits. `null` when it
    /// is not recorded.
    pub person_id: Option<Uuid>,
}
