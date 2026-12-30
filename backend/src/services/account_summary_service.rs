//! `GET /accounts/summary`: every account with its balance in the user's default
//! currency, and the totals the accounts page shows. The conversion and the sums
//! are the ones behind net worth, so the two pages always agree (#28).

use bigdecimal::{BigDecimal, Signed};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::AccountResponse,
    repositories,
    services::exchange_rate_service::ExchangeRateProvider,
    types::{AccountType, CurrencyCode},
};

use super::{account_service, preferences_service};

/// How long the summary waits for rates. The web app gives a request 10 seconds, so
/// a slow rate service must cost some conversions, not the whole accounts page.
const RATES_TIMEOUT: Duration = Duration::from_secs(5);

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
    exchange_provider: Arc<dyn ExchangeRateProvider>,
) -> Result<AccountsSummary, ApiError> {
    let currency = preferences_service::user_primary_currency(pool, user_id).await;
    let accounts = repositories::account::list_visible_by_user(pool, user_id, true).await?;
    let balances = repositories::account::balances_by_account(pool, user_id).await?;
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
        let balance = balances.get(&account.id).unwrap_or(&zero);
        let rate = rates.get(&account.currency);
        let converted = rate.map(|rate| balance * rate);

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
            account: account_service::to_response(account, balance)?,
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

/// The rate from each currency into `target`, asked for together. A currency whose
/// rate fails or takes longer than [`RATES_TIMEOUT`] is absent from the result.
async fn rates_into(
    target: CurrencyCode,
    currencies: HashSet<CurrencyCode>,
    provider: Arc<dyn ExchangeRateProvider>,
) -> HashMap<CurrencyCode, BigDecimal> {
    let one = BigDecimal::from(1);
    let mut lookups = JoinSet::new();
    for from in currencies {
        let (provider, one) = (provider.clone(), one.clone());
        lookups.spawn(async move { (from, provider.convert_currency(&one, from, target).await) });
    }

    let mut rates = HashMap::new();
    let collect = async {
        while let Some(lookup) = lookups.join_next().await {
            if let Ok((from, Ok(rate))) = lookup {
                rates.insert(from, rate);
            }
        }
    };
    if tokio::time::timeout(RATES_TIMEOUT, collect).await.is_err() {
        tracing::warn!(
            "Gave up waiting for exchange rates into {}",
            target.as_str()
        );
    }
    rates
}
