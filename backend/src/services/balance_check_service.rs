//! Compares what each linked person owes here with what their split provider says (#328).
//!
//! Drift detection compares single transactions in a date range. This compares balances, over
//! all time, and explains a difference with the transactions and expenses behind it.
//!
//! It only reads. Amounts are compared per currency and never converted.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use bigdecimal::BigDecimal;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::Value;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::DbPool;
use crate::errors::{ApiError, ApiResult};
use crate::models::balance_check::{
    BalanceCheck, BalanceReason, CurrencyCheck, ReasonCause, ReasonKind,
};
use crate::models::{Person, PersonSplitConfig, SplitProvider as SplitProviderModel};
use crate::repositories;
use crate::repositories::balance_check::{ExpenseLink, PersonSplit};
use crate::services::external_writes::provider_name;
use crate::services::split_provider::{
    CurrencyAmount, SharedExpense, SplitProvider, SplitProviderError, expense_url,
};
use crate::services::split_sync_service::SplitSyncService;
use crate::types::SplitProviderType;
use crate::utils::encryption;

/// How many expenses to look up at the same time.
const LOOKUPS_AT_ONCE: usize = 8;

/// Compare every linked person's balance, without the reasons.
pub async fn check_everyone(
    pool: &DbPool,
    sync: &SplitSyncService,
    user_id: Uuid,
) -> ApiResult<Vec<BalanceCheck>> {
    let people = repositories::person::list_by_user(pool, user_id).await?;
    let person_ids: Vec<Uuid> = people.iter().map(|p| p.id).collect();
    let configs = repositories::person_split_config::find_by_person_ids(pool, person_ids).await?;
    let providers = repositories::split_provider::list_by_user(pool, user_id).await?;
    let linked_ids = configs.iter().map(|c| c.person_id).collect();
    let splits = repositories::balance_check::list_splits(pool, linked_ids).await?;

    let mut balances = HashMap::new();
    for provider in &providers {
        let friend_ids: Vec<String> = configs
            .iter()
            .filter(|c| c.split_provider_id == provider.id)
            .map(|c| c.external_user_id.clone())
            .collect();
        if !friend_ids.is_empty() {
            balances.insert(
                provider.id,
                read_balances(sync, provider, &friend_ids).await,
            );
        }
    }

    let configs: HashMap<Uuid, &PersonSplitConfig> =
        configs.iter().map(|c| (c.person_id, c)).collect();
    Ok(people
        .iter()
        .filter_map(|person| {
            let config = configs.get(&person.id)?;
            let provider = providers
                .iter()
                .find(|p| p.id == config.split_provider_id)?;
            let theirs = balance_of(balances.get(&provider.id)?, provider, config);
            let ours: Vec<&PersonSplit> =
                splits.iter().filter(|s| s.person_id == person.id).collect();
            Some(compare(person, provider, &ours, theirs, None))
        })
        .collect())
}

/// Compare one person's balance and explain the difference.
///
/// `splitpro_public_url` is where links to SplitPro expenses should point.
pub async fn check_person(
    pool: &DbPool,
    sync: &SplitSyncService,
    user_id: Uuid,
    person_id: Uuid,
    splitpro_public_url: Option<&str>,
) -> ApiResult<BalanceCheck> {
    let person = repositories::person::find_by_id(pool, person_id).await?;
    if person.user_id != user_id {
        return Err(ApiError::Forbidden(
            "Person does not belong to user".to_string(),
        ));
    }
    let config = repositories::person_split_config::find_by_person_id(pool, person_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("Person is not linked to a split provider".into()))?;
    let provider = repositories::split_provider::find_by_id(pool, config.split_provider_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("Split provider not found".to_string()))?;

    let friend_ids = [config.external_user_id.clone()];
    let (balances, explained) = tokio::join!(
        read_balances(sync, &provider, &friend_ids),
        read_expenses(pool, sync, &provider, &config),
    );
    let theirs = balance_of(&balances, &provider, &config);
    // Read after the provider, so a sync that ends in between is less likely to show up as a
    // difference.
    let splits = repositories::balance_check::list_splits(pool, vec![person_id]).await?;
    let ours: Vec<&PersonSplit> = splits.iter().collect();

    // Without a balance there is no difference to explain.
    let reasons = theirs.is_ok().then(|| {
        explained.map(|(links, expenses)| {
            let mut reasons = explain(&ours, &links, &expenses);
            for (_, reason) in &mut reasons {
                reason.expense_url = reason
                    .external_expense_id
                    .as_deref()
                    .and_then(|id| expense_url(&provider, id, splitpro_public_url));
            }
            reasons
        })
    });
    Ok(compare(&person, &provider, &ours, theirs, reasons))
}

type Balances = HashMap<String, Vec<CurrencyAmount>>;

/// The provider's implementation and credentials, or why it can't be asked.
pub(crate) fn open(
    sync: &SplitSyncService,
    provider: &SplitProviderModel,
) -> Result<(Arc<dyn SplitProvider>, Value), String> {
    let name = provider_name(provider.provider_type);
    if !provider.is_active {
        return Err(format!("{name} is disconnected. Reconnect it in Settings."));
    }
    let implementation = sync
        .provider(provider.provider_type)
        .ok_or_else(|| format!("{name} is not supported."))?;
    let credentials = provider
        .credentials
        .get("encrypted")
        .and_then(Value::as_str)
        .and_then(|encrypted| {
            encryption::decrypt_credentials(encrypted)
                .inspect_err(|e| tracing::error!("Unreadable credentials {}: {}", provider.id, e))
                .ok()
        })
        .ok_or_else(|| format!("{name}'s sign-in can't be read. Reconnect it in Settings."))?;
    Ok((implementation.clone(), credentials))
}

/// Say in words why a provider didn't answer. The error itself can hold a raw reply, so it
/// only goes to the log.
pub(crate) fn describe_failure(
    provider_type: SplitProviderType,
    error: &SplitProviderError,
) -> String {
    let name = provider_name(provider_type);
    tracing::warn!("Reading {} failed: {:.300}", name, error.to_string());
    if error.requires_reauth() {
        format!("{name} refused the sign-in. Reconnect it in Settings.")
    } else if matches!(error, SplitProviderError::RateLimited(_)) {
        format!("{name} is getting too many requests. Try again in a few minutes.")
    } else {
        format!("{name} didn't answer as expected. Try again later.")
    }
}

async fn read_balances(
    sync: &SplitSyncService,
    provider: &SplitProviderModel,
    friend_ids: &[String],
) -> Result<Balances, String> {
    let (implementation, credentials) = open(sync, provider)?;
    implementation
        .get_friend_balances(&credentials, friend_ids)
        .await
        .map_err(|e| describe_failure(provider.provider_type, &e))
}

/// One person's balance, or why there is none.
fn balance_of(
    balances: &Result<Balances, String>,
    provider: &SplitProviderModel,
    config: &PersonSplitConfig,
) -> Result<Vec<CurrencyAmount>, String> {
    let balances = balances.as_ref().map_err(Clone::clone)?;
    balances
        .get(&config.external_user_id)
        .cloned()
        .ok_or_else(|| {
            format!(
                "{} gives no balance for this friend. Check that they are still your friend there.",
                provider_name(provider.provider_type)
            )
        })
}

/// The sync records on the provider, and every expense with this friend that is there now.
async fn read_expenses(
    pool: &DbPool,
    sync: &SplitSyncService,
    provider: &SplitProviderModel,
    config: &PersonSplitConfig,
) -> Result<(Links, Vec<SharedExpense>), String> {
    let (implementation, credentials) = open(sync, provider)?;
    let friend_id = &config.external_user_id;
    let failed = |e: SplitProviderError| describe_failure(provider.provider_type, &e);
    let mut expenses = implementation
        .get_shared_expenses(&credentials, friend_id)
        .await
        .map_err(failed)?;

    let not_read = |e: ApiError| {
        tracing::error!("Balance check: could not read the sync records: {}", e);
        "The sync records could not be read. Try again later.".to_string()
    };
    let (current, released) = repositories::balance_check::list_links(pool, provider.id)
        .await
        .map_err(not_read)?;
    let splits = repositories::balance_check::list_splits(pool, vec![config.person_id])
        .await
        .map_err(not_read)?;

    // The listing leaves out an expense that no longer names the friend. Ask for each one
    // linked to their splits, so that it isn't taken for deleted.
    let listed: HashSet<&str> = expenses
        .iter()
        .map(|e| e.external_expense_id.as_str())
        .collect();
    let theirs: HashSet<Uuid> = splits.iter().map(|s| s.transaction_id).collect();
    let missing: BTreeSet<String> = current
        .iter()
        .filter(|link| !link.is_deleted && theirs.contains(&link.transaction_id))
        .filter_map(|link| link.external_expense_id.clone())
        .filter(|id| !listed.contains(id.as_str()))
        .collect();
    expenses.extend(
        look_up(&implementation, &credentials, friend_id, missing)
            .await
            .map_err(failed)?,
    );
    Ok((Links { current, released }, expenses))
}

/// Get single expenses, a few at a time. Those that are gone are left out.
async fn look_up(
    provider: &Arc<dyn SplitProvider>,
    credentials: &Value,
    friend_id: &str,
    expense_ids: BTreeSet<String>,
) -> Result<Vec<SharedExpense>, SplitProviderError> {
    let mut waiting = expense_ids.into_iter();
    let mut running = JoinSet::new();
    let mut found = Vec::new();
    loop {
        while running.len() < LOOKUPS_AT_ONCE {
            let Some(id) = waiting.next() else { break };
            let (provider, credentials) = (provider.clone(), credentials.clone());
            let friend_id = friend_id.to_string();
            running.spawn(async move {
                provider
                    .get_shared_expense(&credentials, &id, &friend_id)
                    .await
            });
        }
        match running.join_next().await {
            None => return Ok(found),
            Some(Ok(expense)) => found.extend(expense?),
            Some(Err(e)) => return Err(SplitProviderError::ApiError(e.to_string())),
        }
    }
}

struct Links {
    current: Vec<ExpenseLink>,
    released: Vec<ExpenseLink>,
}

/// The reasons, or why they could not be worked out.
type Explanation = Result<Vec<(String, BalanceReason)>, String>;

/// Put both balances next to each other, per currency.
fn compare(
    person: &Person,
    provider: &SplitProviderModel,
    splits: &[&PersonSplit],
    theirs: Result<Vec<CurrencyAmount>, String>,
    explanation: Option<Explanation>,
) -> BalanceCheck {
    let zero = BigDecimal::from(0);
    let ours = total(
        splits
            .iter()
            .map(|s| (s.currency.as_str().to_string(), &s.amount)),
    );
    let (theirs, unavailable) = match theirs {
        Ok(amounts) => (
            Some(total(
                amounts.iter().map(|a| (a.currency_code.clone(), &a.amount)),
            )),
            None,
        ),
        Err(why) => (None, Some(why)),
    };
    let (reasons, reasons_unavailable) = match explanation {
        Some(Ok(reasons)) => (Some(reasons), None),
        Some(Err(why)) => (None, Some(why)),
        None => (None, None),
    };

    let mut by_currency: BTreeMap<String, Vec<BalanceReason>> = ours
        .keys()
        .chain(theirs.iter().flat_map(BTreeMap::keys))
        .map(|currency| (currency.clone(), Vec::new()))
        .collect();
    let explained = reasons.is_some();
    for (currency, reason) in reasons.into_iter().flatten() {
        by_currency.entry(currency).or_default().push(reason);
    }

    let mut matches = theirs.as_ref().map(|_| true);
    let mut currencies = Vec::new();
    for (currency, mut reasons) in by_currency {
        let balance = ours.get(&currency).unwrap_or(&zero);
        let provider_balance = theirs
            .as_ref()
            .map(|theirs| theirs.get(&currency).unwrap_or(&zero));
        let difference = provider_balance.map(|theirs| balance - theirs);
        if *balance == zero && provider_balance.is_none_or(|b| *b == zero) && reasons.is_empty() {
            continue;
        }
        if difference.as_ref().is_some_and(|d| *d != zero) {
            matches = Some(false);
        }
        let unexplained = difference.as_ref().filter(|_| explained).map(|difference| {
            let explained: BigDecimal = reasons
                .iter()
                .filter_map(|r| r.difference.parse::<BigDecimal>().ok())
                .sum();
            money(&(difference - explained))
        });
        reasons.sort_by(|a, b| b.date.cmp(&a.date));
        currencies.push(CurrencyCheck {
            currency,
            balance: money(balance),
            provider_balance: provider_balance.map(money),
            difference: difference.as_ref().map(money),
            reasons: explained.then_some(reasons),
            unexplained,
        });
    }

    BalanceCheck {
        person_id: person.id,
        person_name: person.name.clone(),
        provider_type: provider.provider_type,
        matches,
        unavailable,
        currencies,
        reasons_unavailable,
    }
}

/// Everything that is not the same on both sides, with the currency it counts in.
fn explain(
    splits: &[&PersonSplit],
    links: &Links,
    expenses: &[SharedExpense],
) -> Vec<(String, BalanceReason)> {
    let zero = BigDecimal::from(0);
    let expense_by_id: HashMap<&str, &SharedExpense> = expenses
        .iter()
        .map(|e| (e.external_expense_id.as_str(), e))
        .collect();
    let mut links_of: HashMap<Uuid, Vec<&ExpenseLink>> = HashMap::new();
    for link in links.current.iter().filter(|link| !link.is_deleted) {
        links_of.entry(link.transaction_id).or_default().push(link);
    }
    let mut reasons = Vec::new();
    let mut accounted_for: HashSet<&str> = HashSet::new();

    for split in splits {
        let links = links_of
            .get(&split.transaction_id)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let linked: BTreeMap<&str, &SharedExpense> = links
            .iter()
            .filter_map(|link| link.external_expense_id.as_deref())
            .filter_map(|id| Some((id, *expense_by_id.get(id)?)))
            .collect();
        accounted_for.extend(linked.keys());

        if linked.is_empty() {
            if split.amount == zero {
                continue;
            }
            let failed = links.iter().find(|link| link.sync_status == "failed");
            let cause = if split.sync_skipped {
                ReasonCause::SyncSkipped
            } else if failed.is_some() {
                ReasonCause::SyncFailed
            } else if links.iter().any(|link| link.external_expense_id.is_some()) {
                ReasonCause::ExpenseDeleted
            } else {
                ReasonCause::NotSynced
            };
            let mut reason = of_split(split, ReasonKind::OnlyHere, Some(cause));
            if cause == ReasonCause::SyncFailed {
                reason.error = failed.and_then(|link| link.last_error.clone());
            }
            reasons.push((split.currency.as_str().to_string(), reason));
            continue;
        }

        let on_provider = total(
            linked
                .values()
                .map(|e| (e.currency_code.clone(), &e.amount)),
        );
        let here = split.currency.as_str();
        let first_id = linked.keys().next().map(|id| id.to_string());
        let elsewhere: Vec<(&String, &BigDecimal)> = on_provider
            .iter()
            .filter(|(currency, amount)| *currency != here && **amount != zero)
            .collect();
        let currency_cause = (!elsewhere.is_empty()).then_some(ReasonCause::DifferentCurrency);

        let theirs = on_provider.get(here);
        if theirs.unwrap_or(&zero) != &split.amount {
            let mut reason = of_split(split, ReasonKind::AmountsDiffer, currency_cause);
            reason.external_expense_id = first_id.clone();
            reason.provider_amount = theirs.map(money);
            reason.difference = money(&(&split.amount - theirs.unwrap_or(&zero)));
            reasons.push((here.to_string(), reason));
        }
        for (currency, amount) in elsewhere {
            let mut reason = of_split(split, ReasonKind::AmountsDiffer, currency_cause);
            reason.external_expense_id = first_id.clone();
            reason.amount = None;
            reason.provider_amount = Some(money(amount));
            reason.difference = money(&-amount);
            reasons.push((currency.clone(), reason));
        }
    }

    // What is left on the provider has no split with this person behind it.
    let current: HashMap<&str, &ExpenseLink> = links
        .current
        .iter()
        .filter(|link| !link.is_deleted)
        .filter_map(|link| Some((link.external_expense_id.as_deref()?, link)))
        .collect();
    let left_behind: HashMap<&str, &ExpenseLink> = links
        .current
        .iter()
        .filter(|link| link.is_deleted)
        .chain(&links.released)
        .filter_map(|link| Some((link.external_expense_id.as_deref()?, link)))
        .collect();
    for expense in expenses {
        let id = expense.external_expense_id.as_str();
        if expense.amount == zero || accounted_for.contains(id) {
            continue;
        }
        let (kind, cause, link) = if let Some(link) = current.get(id) {
            let cause = ReasonCause::NotSplitWithThem;
            (ReasonKind::AmountsDiffer, Some(cause), Some(link))
        } else if let Some(link) = left_behind.get(id) {
            let cause = ReasonCause::NotRemoved;
            (ReasonKind::OnlyOnProvider, Some(cause), Some(link))
        } else {
            (ReasonKind::OnlyOnProvider, None, None)
        };
        reasons.push((
            expense.currency_code.clone(),
            BalanceReason {
                kind,
                cause,
                title: link.map_or_else(|| expense.description.clone(), |l| l.title.clone()),
                date: link.map_or_else(|| expense.date.clone(), |l| timestamp(l.date)),
                transaction_id: link.map(|l| l.transaction_id),
                external_expense_id: Some(id.to_string()),
                expense_url: None,
                amount: None,
                provider_amount: Some(money(&expense.amount)),
                difference: money(&-&expense.amount),
                error: None,
            },
        ));
    }
    reasons
}

fn of_split(split: &PersonSplit, kind: ReasonKind, cause: Option<ReasonCause>) -> BalanceReason {
    BalanceReason {
        kind,
        cause,
        title: split.title.clone(),
        date: timestamp(split.date),
        transaction_id: Some(split.transaction_id),
        external_expense_id: None,
        expense_url: None,
        amount: Some(money(&split.amount)),
        provider_amount: None,
        difference: money(&split.amount),
        error: None,
    }
}

fn total<'a>(
    amounts: impl Iterator<Item = (String, &'a BigDecimal)>,
) -> BTreeMap<String, BigDecimal> {
    let mut totals = BTreeMap::new();
    for (currency, amount) in amounts {
        *totals
            .entry(currency)
            .or_insert_with(|| BigDecimal::from(0)) += amount;
    }
    totals
}

fn money(amount: &BigDecimal) -> String {
    format!("{:.2}", amount)
}

fn timestamp(date: DateTime<Utc>) -> String {
    date.to_rfc3339_opts(SecondsFormat::Secs, true)
}
