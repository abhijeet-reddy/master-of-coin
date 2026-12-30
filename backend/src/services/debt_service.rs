//! What each person owes, worked out from the splits.
//!
//! A split is in its account's currency, so debts are kept per currency and never added
//! across currencies as plain numbers (#347). To get one figure, convert each currency
//! first, as `analytics_service` does for the dashboard.

use std::collections::HashMap;

use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::person::{CurrencyDebt, PersonBalance},
    repositories,
};

/// `GET /people/:id/debts`
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct PersonDebts {
    pub person_id: Uuid,
    pub person_name: String,
    /// One entry per currency they share transactions in; empty when there are none.
    pub debts: Vec<CurrencyDebt>,
}

/// The balance with each of these people, in one query. A person with no live splits has
/// no entry. The caller checks who owns the people.
pub async fn balances_by_person(
    pool: &DbPool,
    person_ids: Vec<Uuid>,
) -> Result<HashMap<Uuid, PersonBalance>, ApiError> {
    let totals = repositories::person::split_totals_by_currency(pool, person_ids).await?;

    let mut balances: HashMap<Uuid, PersonBalance> = HashMap::new();
    for total in &totals {
        let balance = balances.entry(total.person_id).or_default();
        balance.debts.push(total.into());
        // A transaction sits on one account, so no two currencies count the same one.
        balance.transaction_count += total.transaction_count;
    }
    Ok(balances)
}

/// The balance with one person.
pub async fn balance_with(pool: &DbPool, person_id: Uuid) -> Result<PersonBalance, ApiError> {
    let mut balances = balances_by_person(pool, vec![person_id]).await?;
    Ok(balances.remove(&person_id).unwrap_or_default())
}
