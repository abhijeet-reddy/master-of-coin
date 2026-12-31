//! `GET /accounts/summary`: every account with its balance in one currency, and the
//! totals the accounts page shows. That is the user's default currency unless the
//! request names another. The conversion and the sums are the ones behind net worth, so
//! the two pages always agree (#28).

use bigdecimal::{BigDecimal, Signed};
use std::sync::Arc;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::AccountResponse,
    repositories::{self, unit_value::AccountValue},
    services::exchange_rate_service::{ExchangeRateProvider, rates_into},
    types::{AccountType, CurrencyCode},
};

use super::account_service;

/// An account with its balance in the summary's currency.
#[derive(Debug, serde::Serialize)]
pub struct ConvertedAccount {
    #[serde(flatten)]
    pub account: AccountResponse,
    /// None when there is no rate for the account's currency.
    pub converted_balance: Option<String>,
    /// What one unit of the account's currency buys; None when there is no rate.
    pub rate: Option<String>,
}

/// The active accounts of one type.
#[derive(Debug, serde::Serialize)]
pub struct AccountTypeTotal {
    pub account_type: AccountType,
    pub total: String,
}

/// `GET /accounts/summary`. Every total is in `currency`; accounts whose currency is
/// listed in `missing_rates` are left out of them.
#[derive(Debug, serde::Serialize)]
pub struct AccountsSummary {
    pub currency: CurrencyCode,
    /// `assets` plus `liabilities`. Archived accounts count, as they do in net worth.
    pub net: String,
    /// Sum of the balances above zero.
    pub assets: String,
    /// Sum of the balances below zero, so never positive.
    pub liabilities: String,
    pub by_type: Vec<AccountTypeTotal>,
    pub missing_rates: Vec<CurrencyCode>,
    /// Archived accounts included.
    pub accounts: Vec<ConvertedAccount>,
}

/// Summarise the user's accounts. An unavailable rate never fails the request: the
/// accounts it concerns come back without a converted balance.
pub async fn get_accounts_summary(
    pool: &DbPool,
    user_id: Uuid,
    currency: CurrencyCode,
    exchange_provider: Arc<dyn ExchangeRateProvider>,
) -> Result<AccountsSummary, ApiError> {
    let accounts = repositories::account::list_visible_by_user(pool, user_id, true).await?;
    let mut values = repositories::account::values_by_account(pool, user_id).await?;
    let rates = rates_into(
        currency,
        accounts.iter().map(|a| a.currency).collect(),
        exchange_provider,
    )
    .await;

    let zero = BigDecimal::from(0);
    let mut assets = zero.clone();
    let mut liabilities = zero.clone();
    let mut by_type: Vec<(AccountType, BigDecimal)> = Vec::new();
    let mut missing_rates: Vec<CurrencyCode> = Vec::new();
    let mut converted_accounts = Vec::with_capacity(accounts.len());

    for account in accounts {
        let current = values
            .remove(&account.id)
            .unwrap_or_else(|| AccountValue::ledger(zero.clone()));
        let rate = rates.get(&account.currency);
        let converted = rate.map(|rate| &current.balance * rate);

        match &converted {
            Some(value) if value.is_negative() => liabilities += value,
            Some(value) => assets += value,
            None if missing_rates.contains(&account.currency) => {}
            None => missing_rates.push(account.currency),
        }
        if account.is_active() {
            let value = converted.as_ref().unwrap_or(&zero);
            match by_type.iter_mut().find(|(t, _)| *t == account.account_type) {
                Some((_, total)) => *total += value,
                None => by_type.push((account.account_type, value.clone())),
            }
        }

        converted_accounts.push(ConvertedAccount {
            converted_balance: converted.map(|value| value.to_string()),
            rate: rate.map(|rate| rate.to_string()),
            account: account_service::to_response(account, &current)?,
        });
    }

    missing_rates.sort_by_key(|currency| currency.as_str());
    Ok(AccountsSummary {
        currency,
        net: (&assets + &liabilities).to_string(),
        assets: assets.to_string(),
        liabilities: liabilities.to_string(),
        by_type: by_type
            .into_iter()
            .map(|(account_type, total)| AccountTypeTotal {
                account_type,
                total: total.to_string(),
            })
            .collect(),
        missing_rates,
        accounts: converted_accounts,
    })
}
