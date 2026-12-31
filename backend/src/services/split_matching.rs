//! Finds the expenses a split may already be on, before it is saved (#365).
//!
//! It only reads and it decides nothing for the user: it says what is there, how each
//! expense differs, and what can safely be picked in advance.
//!
//! | | Rule |
//! | --- | --- |
//! | Suggested | the user and at least one of the same people are on it, it is at most [`DAYS_APART`] days away, and its amount is within 5% or 2.00, whichever is more |
//! | Exact | [`LocalExpense::agrees_with`], so what the sync and the drift check call equal, at most [`DAYS_APART_EXACT`] days away |
//! | Picked in advance | the only exact match, or a new entry when nothing at all is like the split |
//! | Left out | expenses linked to another transaction |
//! | Another currency | compared at today's rate, and never exact |

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bigdecimal::BigDecimal;
use blake2::{Blake2s256, Digest};
use chrono::{DateTime, NaiveDate, Utc};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::AppState;
use crate::errors::{ApiError, ApiResult};
use crate::models::split_match::{
    ExpensePerson, MatchReason, MatchStatus, Preselected, ProviderMatches, RowMatches,
    SplitMatchRow, Suggestion,
};
use crate::models::{Account, Person, PersonSplitConfig, SplitProvider as SplitProviderModel};
use crate::repositories;
use crate::repositories::balance_check::ExpenseLink;
use crate::services::balance_check_service::{describe_failure, open};
use crate::services::debt_split::BillPeople;
use crate::services::exchange_rate_service::rates_into;
use crate::services::external_writes::provider_name;
use crate::services::split_comparison::{DebtDetails, LocalExpense, is_between_people};
use crate::services::split_provider::{
    ExternalExpenseDetail, ExternalExpenseUser, SplitProviderError, expense_url,
};
use crate::services::split_sync_service::{
    SplitSyncService, expenses_between, extract_external_user_id, shares_by_user,
};
use crate::types::{AccountType, CurrencyCode};
use crate::utils::decimal::money_string;

/// How far apart a suggested expense can be, in calendar days (UTC, as providers count them).
const DAYS_APART: i64 = 7;
/// How far apart an exact match can be: what the sync has always accepted.
const DAYS_APART_EXACT: i64 = 3;
/// How many people's expenses to read at the same time.
const READS_AT_ONCE: usize = 4;
/// How long what was read is used again, so that typing doesn't ask the provider each time.
const KEEP_FOR: Duration = Duration::from_secs(60);

/// Whether what was read in the last minute may be used again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reads {
    Recent,
    /// Ask the provider now: a save is about to rely on it.
    Fresh,
}

type Expenses = Arc<Vec<ExternalExpenseDetail>>;

/// A friend on a provider connection. The time tells a new sign-in from the one before.
type SearchKey = (Uuid, DateTime<Utc>, String);

struct Search {
    first: NaiveDate,
    last: NaiveDate,
    read_at: Instant,
    expenses: Expenses,
}

/// What was read from the providers in the last [`KEEP_FOR`].
#[derive(Clone, Default)]
pub struct RecentSearches(Arc<Mutex<HashMap<SearchKey, Search>>>);

impl RecentSearches {
    fn get(&self, key: &SearchKey, first: NaiveDate, last: NaiveDate) -> Option<Expenses> {
        let searches = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let search = searches.get(key)?;
        let covers = search.first <= first && last <= search.last;
        (covers && search.read_at.elapsed() < KEEP_FOR).then(|| search.expenses.clone())
    }

    fn keep(&self, key: SearchKey, search: Search) {
        let mut searches = self.0.lock().unwrap_or_else(|e| e.into_inner());
        searches.retain(|_, kept| kept.read_at.elapsed() < KEEP_FOR);
        searches.insert(key, search);
    }
}

/// One row's part on one provider, as the expense a save would make of it.
struct Wanted<'a> {
    row: usize,
    provider: &'a SplitProviderModel,
    title: &'a str,
    day: NaiveDate,
    amount: &'a BigDecimal,
    currency: CurrencyCode,
    /// The people who are on this provider, by their id there
    splits: Vec<(&'a str, &'a BigDecimal)>,
    debt: Option<&'a DebtDetails>,
    is_payment: bool,
    transaction_id: Option<Uuid>,
}

/// What a provider answered, for the people that were asked about.
struct Found {
    owner_id: String,
    by_friend: HashMap<String, Expenses>,
}

/// Look for every row at once. People and accounts must be the user's own.
pub async fn preview(
    state: &AppState,
    user_id: Uuid,
    rows: &[SplitMatchRow],
    reads: Reads,
) -> ApiResult<Vec<RowMatches>> {
    let sync = state
        .split_sync
        .as_ref()
        .ok_or_else(|| ApiError::Configuration("Split sync service not configured".to_string()))?;
    let pool = &state.db;
    for id in rows.iter().filter_map(|row| row.transaction_id) {
        repositories::transaction::ensure_owned(pool, id, user_id)?;
    }
    let accounts: HashMap<Uuid, Account> = repositories::account::list_by_user(pool, user_id)
        .await?
        .into_iter()
        .map(|account| (account.id, account))
        .collect();
    let people: HashMap<Uuid, Person> = repositories::person::list_by_user(pool, user_id)
        .await?
        .into_iter()
        .map(|person| (person.id, person))
        .collect();
    let configs: HashMap<Uuid, PersonSplitConfig> =
        repositories::person_split_config::find_by_person_ids(
            pool,
            people.keys().copied().collect(),
        )
        .await?
        .into_iter()
        .map(|config| (config.person_id, config))
        .collect();
    let providers = repositories::split_provider::list_by_user(pool, user_id).await?;

    let debts: Vec<Option<DebtDetails>> = rows.iter().map(debt_details).collect();
    // What is left between the user and the payer of each bill, as a save stores it.
    let owed_to_payer: Vec<Option<BigDecimal>> = rows
        .iter()
        .map(|row| {
            let other = row.paid_by_other.as_ref()?;
            let payer = people.get(&other.payer_person_id)?;
            let bill = BillPeople::new(payer, configs.get(&payer.id), &providers);
            Some(bill.split(&row.amount, other.expense_participants.as_deref()))
        })
        .collect();
    let mut answers = Vec::with_capacity(rows.len());
    let mut wanted = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let (currency, account_type) = match (&row.account_id, &row.paid_by_other) {
            (Some(id), _) => accounts
                .get(id)
                .map(|account| (account.currency, account.account_type))
                .ok_or_else(|| ApiError::NotFound("Account not found".to_string()))?,
            (None, other) => (
                other
                    .as_ref()
                    .and_then(|other| other.currency)
                    .unwrap_or(CurrencyCode::Eur),
                AccountType::Debt,
            ),
        };
        let splits: Vec<(Uuid, &BigDecimal)> = match &row.paid_by_other {
            Some(other) => vec![(
                other.payer_person_id,
                owed_to_payer[index].as_ref().unwrap_or(&row.amount),
            )],
            None => row
                .splits
                .iter()
                .map(|s| (s.person_id, &s.amount))
                .collect(),
        };
        if splits.iter().any(|(id, _)| !people.contains_key(id)) {
            return Err(ApiError::NotFound("Person not found".to_string()));
        }

        let not_connected: Vec<Uuid> = splits
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| !configs.contains_key(id))
            .collect();
        // The rule the sync refuses by (#106, #363): an expense can't leave somebody out.
        let blocked = !not_connected.is_empty()
            && !is_between_people(&row.amount, account_type, row.is_payment);
        let mut on_row = Vec::new();
        for provider in &providers {
            let splits: Vec<(&str, &BigDecimal)> = splits
                .iter()
                .filter_map(|(id, amount)| {
                    let config = configs.get(id)?;
                    (config.split_provider_id == provider.id)
                        .then_some((config.external_user_id.as_str(), *amount))
                })
                .collect();
            if splits.is_empty() {
                continue;
            }
            let mut answer = ProviderMatches {
                provider_type: provider.provider_type,
                status: MatchStatus::Checked,
                message: None,
                linked_expense_id: None,
                seen: None,
                preselected: None,
                suggestions: Vec::new(),
                not_compared: 0,
            };
            if blocked {
                let names: Vec<&str> = not_connected
                    .iter()
                    .filter_map(|id| people.get(id).map(|person| person.name.as_str()))
                    .collect();
                answer.status = MatchStatus::Blocked;
                answer.message = Some(format!(
                    "Not connected to a split provider: {}. Nothing can be sent to {} until they are.",
                    names.join(", "),
                    provider_name(provider.provider_type)
                ));
            }
            wanted.push((
                on_row.len(),
                Wanted {
                    row: index,
                    provider,
                    title: &row.title,
                    day: row.date.date_naive(),
                    amount: &row.amount,
                    currency,
                    splits,
                    debt: debts[index]
                        .as_ref()
                        .filter(|_| account_type == AccountType::Debt),
                    is_payment: row.is_payment,
                    transaction_id: row.transaction_id,
                },
            ));
            on_row.push(answer);
        }
        answers.push(RowMatches {
            key: row.key.clone(),
            providers: on_row,
            not_connected,
        });
    }

    for provider in &providers {
        let mut here: Vec<(usize, &Wanted)> = wanted
            .iter()
            .filter(|(_, w)| w.provider.id == provider.id)
            .map(|(place, w)| (*place, w))
            .collect();
        if here.is_empty() {
            continue;
        }
        let links = Links::read(state, provider).await?;
        here.retain(|(place, w)| {
            let answer = &mut answers[w.row].providers[*place];
            if let Some(expense_id) = w.transaction_id.and_then(|id| links.of(id)) {
                answer.status = MatchStatus::Linked;
                answer.message = None;
                answer.linked_expense_id = Some(expense_id.to_string());
            }
            answer.status == MatchStatus::Checked
        });
        if here.is_empty() {
            continue;
        }

        let on_provider: Vec<&Wanted> = here.iter().map(|(_, w)| *w).collect();
        let found = match read_expenses(sync, provider, &on_provider, reads).await {
            Ok(found) => found,
            Err(why) => {
                for (place, w) in &here {
                    let answer = &mut answers[w.row].providers[*place];
                    answer.status = MatchStatus::Unreachable;
                    answer.message = Some(why.clone());
                }
                continue;
            }
        };
        let names: HashMap<&str, &str> = configs
            .values()
            .filter(|config| config.split_provider_id == provider.id)
            .filter_map(|config| {
                let person = people.get(&config.person_id)?;
                Some((config.external_user_id.as_str(), person.name.as_str()))
            })
            .collect();
        let candidates: Vec<Vec<&ExternalExpenseDetail>> = on_provider
            .iter()
            .map(|w| w.candidates(&found, &links))
            .collect();
        let rates = read_rates(state, &on_provider, &candidates).await;

        let public_url = state.config.splitpro_public_url.as_deref();
        for ((place, w), candidates) in here.iter().zip(candidates) {
            let answer = &mut answers[w.row].providers[*place];
            let mut ranked = Vec::new();
            for expense in candidates {
                match w.compare(expense, &found.owner_id, &rates) {
                    Compared::Similar(rank, exact, reasons) => {
                        let suggestion = Suggestion {
                            expense_id: expense.external_expense_id.clone(),
                            title: expense.description.clone(),
                            date: expense.date.clone(),
                            cost: money_string(&number(&expense.cost).unwrap_or_default()),
                            currency: expense.currency_code.clone(),
                            expense_url: expense_url(
                                provider,
                                &expense.external_expense_id,
                                public_url,
                            ),
                            exact,
                            reasons,
                            people: people_on(expense, &found.owner_id, &names),
                        };
                        ranked.push((rank, suggestion, expense));
                    }
                    Compared::Different => {}
                    Compared::Unknown => answer.not_compared += 1,
                }
            }
            ranked.sort_by(|a, b| a.0.cmp(&b.0));
            let expenses = ranked.iter().map(|(_, _, expense)| *expense).collect();
            answer.seen = Some(w.fingerprint(&found.owner_id, expenses));
            answer.suggestions = ranked.into_iter().map(|(_, s, _)| s).collect();
        }
        preselect(&here, &mut answers);
    }
    Ok(answers)
}

/// Pick what is safe to pick. An expense that several of the rows match exactly belongs to
/// one of them, and nothing says which.
fn preselect(here: &[(usize, &Wanted)], answers: &mut [RowMatches]) {
    let mut only_matches = Vec::new();
    let mut matched: HashMap<String, usize> = HashMap::new();
    for (place, w) in here {
        let answer = &mut answers[w.row].providers[*place];
        if answer.suggestions.is_empty() && answer.not_compared == 0 {
            answer.preselected = Some(Preselected::Create);
        }
        let exact: Vec<&String> = answer
            .suggestions
            .iter()
            .filter(|s| s.exact)
            .map(|s| &s.expense_id)
            .collect();
        for id in &exact {
            *matched.entry((*id).clone()).or_default() += 1;
        }
        if let [only] = exact[..] {
            only_matches.push((*place, w.row, only.clone()));
        }
    }
    for (place, row, expense_id) in only_matches {
        if matched[&expense_id] == 1 {
            answers[row].providers[place].preselected = Some(Preselected::Link { expense_id });
        }
    }
}

fn debt_details(row: &SplitMatchRow) -> Option<DebtDetails> {
    let Some(other) = &row.paid_by_other else {
        // Only used when the account turns out to be a debt account.
        return Some(DebtDetails {
            total_cost: row.amount.abs(),
            participants: None,
        });
    };
    Some(DebtDetails {
        total_cost: other.total_cost.clone().unwrap_or_else(|| row.amount.abs()),
        participants: other.expense_participants.clone(),
    })
}

/// Which transactions have which expenses on one provider.
struct Links {
    current: Vec<ExpenseLink>,
    released: Vec<ExpenseLink>,
}

impl Links {
    async fn read(state: &AppState, provider: &SplitProviderModel) -> ApiResult<Self> {
        let (current, released) =
            repositories::balance_check::list_links(&state.db, provider.id).await?;
        Ok(Self { current, released })
    }

    /// The expense this transaction is linked to.
    fn of(&self, transaction_id: Uuid) -> Option<&str> {
        self.current
            .iter()
            .filter(|link| link.transaction_id == transaction_id && link.sync_status != "deleted")
            .find_map(|link| link.external_expense_id.as_deref())
    }

    /// Expenses other transactions are linked to, or have left behind to be deleted (#109).
    fn taken(&self, by_others_than: Option<Uuid>) -> HashSet<&str> {
        self.current
            .iter()
            .chain(&self.released)
            .filter(|link| Some(link.transaction_id) != by_others_than)
            .filter_map(|link| link.external_expense_id.as_deref())
            .collect()
    }
}

/// Read every person's expenses once, for all the dates the rows need.
async fn read_expenses(
    sync: &SplitSyncService,
    provider: &SplitProviderModel,
    wanted: &[&Wanted<'_>],
    reads: Reads,
) -> Result<Found, String> {
    let (implementation, credentials) = open(sync, provider)?;
    let owner_id = extract_external_user_id(&credentials).ok_or_else(|| {
        format!(
            "{}'s sign-in can't be read. Reconnect it in Settings.",
            provider_name(provider.provider_type)
        )
    })?;
    let window = chrono::Duration::days(DAYS_APART);
    let mut periods: BTreeMap<&str, (NaiveDate, NaiveDate)> = BTreeMap::new();
    for w in wanted {
        let (first, last) = (w.day - window, w.day + window);
        for (friend_id, _) in &w.splits {
            let period = periods.entry(friend_id).or_insert((first, last));
            *period = (period.0.min(first), period.1.max(last));
        }
    }

    let mut by_friend = HashMap::new();
    let mut waiting = periods.into_iter();
    let mut running: JoinSet<Result<(String, Expenses), SplitProviderError>> = JoinSet::new();
    loop {
        while running.len() < READS_AT_ONCE {
            let Some((friend_id, (first, last))) = waiting.next() else {
                break;
            };
            let friend_id = friend_id.to_string();
            let key = (provider.id, provider.updated_at, friend_id.clone());
            if reads == Reads::Recent
                && let Some(expenses) = sync.recent_searches().get(&key, first, last)
            {
                by_friend.insert(friend_id, expenses);
                continue;
            }
            let (implementation, credentials) = (implementation.clone(), credentials.clone());
            let searches = sync.recent_searches().clone();
            running.spawn(async move {
                let read_at = Instant::now();
                let expenses: Expenses = expenses_between(
                    implementation.as_ref(),
                    &credentials,
                    Some(&friend_id),
                    first,
                    last,
                )
                .await?
                .into();
                let search = Search {
                    first,
                    last,
                    read_at,
                    expenses: expenses.clone(),
                };
                searches.keep(key, search);
                Ok((friend_id, expenses))
            });
        }
        match running.join_next().await {
            None => {
                return Ok(Found {
                    owner_id,
                    by_friend,
                });
            }
            Some(Ok(Ok((friend_id, expenses)))) => {
                by_friend.insert(friend_id, expenses);
            }
            Some(Ok(Err(e))) => return Err(describe_failure(provider.provider_type, &e)),
            Some(Err(e)) => {
                let e = SplitProviderError::ApiError(e.to_string());
                return Err(describe_failure(provider.provider_type, &e));
            }
        }
    }
}

/// Today's rate from an expense's currency into a row's.
type Rates = HashMap<(CurrencyCode, CurrencyCode), BigDecimal>;

async fn read_rates(
    state: &AppState,
    wanted: &[&Wanted<'_>],
    candidates: &[Vec<&ExternalExpenseDetail>],
) -> Rates {
    let mut needed: HashMap<CurrencyCode, HashSet<CurrencyCode>> = HashMap::new();
    for (w, expenses) in wanted.iter().zip(candidates) {
        for expense in expenses {
            if let Some(currency) = CurrencyCode::from_code(&expense.currency_code)
                && currency != w.currency
            {
                needed.entry(w.currency).or_default().insert(currency);
            }
        }
    }
    let mut rates = HashMap::new();
    for (into, currencies) in needed {
        let found = rates_into(into, currencies, state.exchange_rate_provider.clone()).await;
        rates.extend(found.into_iter().map(|(from, rate)| ((from, into), rate)));
    }
    rates
}

/// Where a suggestion comes in the list, best first: an exact match, the same people paying
/// the same way round, the smallest difference in amount, then in days, the same title.
type Rank = (bool, bool, BigDecimal, i64, bool, String);

enum Compared {
    Similar(Rank, bool, Vec<MatchReason>),
    Different,
    Unknown,
}

impl Wanted<'_> {
    fn local(&self) -> LocalExpense<'_> {
        LocalExpense {
            amount: self.amount,
            currency: self.currency,
            splits: self.splits.clone(),
            debt: self.debt,
            is_payment: self.is_payment,
        }
    }

    /// Whether only the user's own share is known, of something someone else paid.
    fn knows_only_own_share(&self) -> bool {
        self.debt.is_some_and(|debt| debt.participants.is_none())
    }

    /// The free expenses of these days with one of the same people.
    fn candidates<'e>(&self, found: &'e Found, links: &Links) -> Vec<&'e ExternalExpenseDetail> {
        let taken = links.taken(self.transaction_id);
        let mut seen = HashSet::new();
        self.splits
            .iter()
            .filter_map(|(friend_id, _)| found.by_friend.get(*friend_id))
            .flat_map(|expenses| expenses.iter())
            .filter(|e| !taken.contains(e.external_expense_id.as_str()))
            .filter(|e| self.days_until(e).is_none_or(|d| d.abs() <= DAYS_APART))
            .filter(|e| seen.insert(e.external_expense_id.as_str()))
            .collect()
    }

    /// Calendar days from this to the expense. `None` when its date can't be read.
    fn days_until(&self, expense: &ExternalExpenseDetail) -> Option<i64> {
        let day = NaiveDate::from_str(expense.date.get(..10)?).ok()?;
        Some((day - self.day).num_days())
    }

    fn compare(&self, expense: &ExternalExpenseDetail, owner_id: &str, rates: &Rates) -> Compared {
        let shares = shares_by_user(expense.users.iter().map(as_row));
        let (Some(theirs), Some(cost), Some(days)) =
            (shares, number(&expense.cost), self.days_until(expense))
        else {
            return Compared::Unknown;
        };
        let zero = BigDecimal::from(0);
        let Some((owner_paid, owner_owes)) = theirs.get(owner_id) else {
            return Compared::Different;
        };
        if !self.splits.iter().any(|(id, _)| theirs.contains_key(id)) {
            return Compared::Different;
        }

        let local = self.local();
        let their_net = owner_paid - owner_owes;
        // Of a debt with only the user's own share, the rest of the bill isn't known.
        let (ours, theirs_amount) = if self.knows_only_own_share() {
            (self.amount.abs(), their_net.abs())
        } else {
            (local.cost(), cost)
        };
        let same_currency = expense.currency_code == self.currency.as_str();
        let compared = if same_currency {
            theirs_amount
        } else {
            let rate = CurrencyCode::from_code(&expense.currency_code)
                .and_then(|currency| rates.get(&(currency, self.currency)));
            match rate {
                Some(rate) => (theirs_amount * rate).round(2),
                None => return Compared::Unknown,
            }
        };
        let difference = &compared - &ours;
        let allowed =
            (&ours * BigDecimal::from(5) / BigDecimal::from(100)).max(BigDecimal::from(2));
        if difference.abs() > allowed {
            return Compared::Different;
        }

        let our_shares = local.shares(owner_id);
        let our_net = if self.knows_only_own_share() {
            self.amount.clone()
        } else {
            our_shares
                .iter()
                .filter(|s| s.external_user_id == owner_id)
                .map(|s| &s.paid - &s.owed)
                .sum()
        };
        let same_way = (our_net > zero) == (their_net > zero);
        let our_people: BTreeSet<&str> = our_shares
            .iter()
            .filter(|s| s.paid != zero || s.owed != zero)
            .map(|s| s.external_user_id.as_str())
            .chain([owner_id])
            .collect();
        let same_people = self.knows_only_own_share()
            || our_people == theirs.keys().copied().collect::<BTreeSet<_>>();
        let agrees = local.agrees_with(expense, owner_id);
        let exact = agrees && same_people && days.abs() <= DAYS_APART_EXACT;

        let mut reasons = Vec::new();
        if !same_currency {
            reasons.push(MatchReason::Currency {
                converted: money_string(&compared),
            });
        } else if difference != zero {
            reasons.push(MatchReason::Amount {
                difference: money_string(&difference),
            });
        }
        if !same_way {
            reasons.push(MatchReason::Direction);
        }
        if !same_people {
            reasons.push(MatchReason::People);
        } else if same_way && same_currency && difference == zero && !agrees {
            reasons.push(MatchReason::Shares);
        }
        if days != 0 {
            reasons.push(MatchReason::Date { days });
        }

        let same_title =
            expense.description.trim().to_lowercase() == self.title.trim().to_lowercase();
        let rank = (
            !exact,
            !(same_people && same_way),
            difference.abs(),
            days.abs(),
            !same_title,
            expense.external_expense_id.clone(),
        );
        Compared::Similar(rank, exact, reasons)
    }

    /// Changes when the figures a save would send do, or anything about a suggestion. The
    /// title is left out: it only orders the list. So is an exchange rate.
    fn fingerprint(&self, owner_id: &str, mut expenses: Vec<&ExternalExpenseDetail>) -> String {
        let plain = |number: &BigDecimal| number.normalized().to_string();
        let mut own: Vec<String> = self
            .local()
            .shares(owner_id)
            .iter()
            .map(|s| {
                format!(
                    "{:?} {} {}",
                    s.external_user_id,
                    plain(&s.paid),
                    plain(&s.owed)
                )
            })
            .collect();
        own.sort();
        let mut hash = Blake2s256::new();
        hash.update(format!(
            "{} {} {} {:?}",
            self.provider.provider_type,
            self.currency.as_str(),
            self.day,
            own
        ));
        hash.update(plain(self.amount));
        expenses.sort_by(|a, b| a.external_expense_id.cmp(&b.external_expense_id));
        for e in expenses {
            let mut users: Vec<_> = e.users.iter().map(as_row).collect();
            users.sort();
            hash.update(format!(
                "\n{:?}",
                (
                    &e.external_expense_id,
                    &e.description,
                    &e.cost,
                    &e.currency_code,
                    &e.date,
                    users
                )
            ));
        }
        hex::encode(&hash.finalize()[..16])
    }
}

fn as_row(user: &ExternalExpenseUser) -> (&str, &str, &str) {
    (
        &user.external_user_id,
        user.paid_share.trim(),
        user.owed_share.trim(),
    )
}

fn number(text: &str) -> Option<BigDecimal> {
    BigDecimal::from_str(text.trim()).ok()
}

/// Everyone who paid or owes something, by the name they have here when they are linked.
fn people_on(
    expense: &ExternalExpenseDetail,
    owner_id: &str,
    names: &HashMap<&str, &str>,
) -> Vec<ExpensePerson> {
    let zero = BigDecimal::from(0);
    expense
        .users
        .iter()
        .filter_map(|user| {
            let paid = number(&user.paid_share)?;
            let owed = number(&user.owed_share)?;
            let own_name = format!("{} {}", user.first_name, user.last_name);
            (paid != zero || owed != zero).then(|| ExpensePerson {
                name: names
                    .get(user.external_user_id.as_str())
                    .copied()
                    .unwrap_or(own_name.trim())
                    .to_string(),
                is_you: user.external_user_id == owner_id,
                paid: money_string(&paid),
                owed: money_string(&owed),
            })
        })
        .collect()
}
