//! Holding a save to the choice the user made about its split links (#365).
//!
//! 1. [`check`] looks again, right before the save. When what the user saw no longer holds,
//!    nothing is saved and the answer lists what is there now.
//! 2. The choice is written with the transaction (`repositories::split_link_review`).
//! 3. The sync carries it out (`SplitSyncService::carry_out_choice`).
//! 4. [`results`] tells the caller how it ended.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use bigdecimal::BigDecimal;
use uuid::Uuid;

use crate::AppState;
use crate::errors::{ApiError, ApiResult};
use crate::models::debt_transaction_metadata::ExpenseParticipantInput;
use crate::models::split_link::{
    ChangedLink, LinkChange, ResolveLink, ResolveStatus, ResolvedLink, SplitLinkAction,
    SplitLinkInput, SplitLinkResult, SplitLinkStatus, WaitingLink, WaitingMatches,
};
use crate::models::split_match::{MatchStatus, PaidByOther, SplitMatchRequest, SplitMatchRow};
use crate::models::transaction::TransactionSplitInput;
use crate::models::{
    CreateDebtTransactionRequest, CreateTransactionRequest, UpdateTransactionRequest,
};
use crate::repositories;
use crate::services::debt_split::BillPeople;
use crate::services::external_writes::provider_name;
use crate::services::split_matching::{self, Reads};
use crate::types::SplitProviderType;

/// Look at the providers again for every choice that says what it was made from.
///
/// `rows` are the transactions about to be saved, each with its choices. A provider that
/// can't be read now is not "no match": the transaction can still be saved, and its choice
/// becomes "ask me later".
pub async fn check(
    state: &AppState,
    user_id: Uuid,
    rows: Vec<(SplitMatchRow, &mut Vec<SplitLinkInput>)>,
) -> ApiResult<()> {
    let changed = look_again(state, user_id, rows).await?;
    if changed.is_empty() {
        Ok(())
    } else {
        Err(ApiError::LinksChanged(changed))
    }
}

/// The choices that no longer hold.
async fn look_again(
    state: &AppState,
    user_id: Uuid,
    rows: Vec<(SplitMatchRow, &mut Vec<SplitLinkInput>)>,
) -> ApiResult<Vec<ChangedLink>> {
    let mut taken: HashSet<(SplitProviderType, String)> = HashSet::new();
    for (row, links) in &rows {
        for link in links.iter() {
            if let SplitLinkAction::Link { expense_id } = &link.action
                && !taken.insert((link.provider_type, expense_id.clone()))
            {
                return Err(ApiError::Validation(format!(
                    "{}: that expense on {} is picked for another row too",
                    row.title,
                    provider_name(link.provider_type)
                )));
            }
        }
    }

    let stated = |link: &SplitLinkInput| {
        let writes = matches!(
            link.action,
            SplitLinkAction::Link { .. } | SplitLinkAction::Create
        );
        link.seen.is_some() && writes
    };
    let mut choices: Vec<(usize, String, &mut Vec<SplitLinkInput>)> = Vec::new();
    let mut look_up = Vec::new();
    for (index, (mut row, links)) in rows.into_iter().enumerate() {
        if links.iter().any(stated) {
            row.key = index.to_string();
            choices.push((index, row.title.clone(), links));
            look_up.push(row);
        }
    }
    if look_up.is_empty() {
        return Ok(Vec::new());
    }

    let request = SplitMatchRequest { rows: look_up };
    request.check()?;
    let found = split_matching::preview(state, user_id, &request.rows, Reads::Fresh).await?;
    let mut changed = Vec::new();
    for ((index, title, links), row) in choices.into_iter().zip(found) {
        let mut providers: HashMap<_, _> = row
            .providers
            .into_iter()
            .map(|p| (p.provider_type, p))
            .collect();
        for link in links.iter_mut().filter(|link| stated(link)) {
            // Nobody of the split is there: refused when it is stored.
            let Some(now) = providers.remove(&link.provider_type) else {
                continue;
            };
            match now.status {
                MatchStatus::Unreachable => link.action = SplitLinkAction::Review,
                MatchStatus::Linked => {}
                MatchStatus::Checked if now.seen == link.seen => {}
                MatchStatus::Checked | MatchStatus::Blocked => {
                    let why = match &link.action {
                        SplitLinkAction::Link { expense_id }
                            if now.suggestions.iter().all(|s| s.expense_id != *expense_id) =>
                        {
                            LinkChange::Gone
                        }
                        _ => LinkChange::Changed,
                    };
                    changed.push(ChangedLink {
                        title: title.clone(),
                        index,
                        why,
                        now,
                    });
                }
            }
        }
    }
    Ok(changed)
}

/// What the providers have for everything that waits, in the order of the list.
pub async fn waiting_matches(
    state: &AppState,
    user_id: Uuid,
    reads: Reads,
) -> ApiResult<Vec<WaitingMatches>> {
    let waiting = repositories::split_link_review::list_waiting(&state.db, user_id).await?;
    let mut rows = Vec::new();
    for item in &waiting {
        let mut row = row_for_edit(state, item.transaction_id, &no_edit()).await?;
        row.key = item.id.to_string();
        rows.push(row);
    }
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let found = split_matching::preview(state, user_id, &rows, reads).await?;
    Ok(waiting
        .into_iter()
        .zip(found)
        .filter_map(|(item, row)| {
            let now = row
                .providers
                .into_iter()
                .find(|p| p.provider_type == item.provider_type)?;
            Some(WaitingMatches { id: item.id, now })
        })
        .collect())
}

/// Carry out many answers. Each ends on its own: one that fails doesn't undo the others.
pub async fn resolve(
    state: &AppState,
    user_id: Uuid,
    answers: Vec<ResolveLink>,
) -> ApiResult<Vec<ResolvedLink>> {
    if answers.is_empty() || answers.len() > MAX_ANSWERS {
        return Err(ApiError::Validation(format!(
            "Send between 1 and {MAX_ANSWERS} answers"
        )));
    }
    let sync = state
        .split_sync
        .as_ref()
        .ok_or_else(|| ApiError::Configuration("Split sync service not configured".to_string()))?;
    let waiting: HashMap<Uuid, WaitingLink> =
        repositories::split_link_review::list_waiting(&state.db, user_id)
            .await?
            .into_iter()
            .map(|item| (item.id, item))
            .collect();

    let mut open = Vec::new();
    let mut ended: HashMap<Uuid, ResolvedLink> = HashMap::new();
    let ids: Vec<Uuid> = answers.iter().map(|answer| answer.id).collect();
    for answer in answers {
        let Some(item) = waiting.get(&answer.id) else {
            ended.insert(answer.id, resolved(answer.id, ResolveStatus::Gone, None));
            continue;
        };
        let row = row_for_edit(state, item.transaction_id, &no_edit()).await?;
        let choice = SplitLinkInput {
            provider_type: item.provider_type,
            action: answer.action,
            seen: answer.seen,
        };
        open.push((item, row, vec![choice]));
    }
    let rows = open
        .iter_mut()
        .map(|(_, row, links)| (row.clone(), links))
        .collect();
    let changed: HashSet<usize> = look_again(state, user_id, rows)
        .await?
        .into_iter()
        .map(|link| link.index)
        .collect();

    for (index, (item, _, links)) in open.into_iter().enumerate() {
        if changed.contains(&index) {
            ended.insert(item.id, resolved(item.id, ResolveStatus::Changed, None));
            continue;
        }
        let transaction_id = item.transaction_id;
        let to_store = links.clone();
        let stored = repositories::in_transaction(&state.db, "answer a split link", move |conn| {
            repositories::split_link_review::store_conn(
                conn,
                user_id,
                transaction_id,
                Some(&to_store),
            )
        })
        .await;
        if let Err(e) = stored {
            let why = e.reason_or("Something went wrong on our side");
            ended.insert(
                item.id,
                resolved(item.id, ResolveStatus::Waiting, Some(why)),
            );
            continue;
        }
        if links[0].action != SplitLinkAction::Local
            && let Err(e) = sync
                .sync_transaction_on(transaction_id, item.provider_type)
                .await
        {
            // The reason is stored with what still waits, and read below.
            tracing::warn!("Answer for transaction {} failed: {}", transaction_id, e);
        }
        let result = results(state, transaction_id, &links).await?.remove(0);
        let status = match result.status {
            SplitLinkStatus::Synced => ResolveStatus::Synced,
            SplitLinkStatus::Local => ResolveStatus::Local,
            SplitLinkStatus::Waiting => ResolveStatus::Waiting,
        };
        ended.insert(item.id, resolved(item.id, status, result.detail));
    }
    Ok(ids.iter().filter_map(|id| ended.remove(id)).collect())
}

/// Each new entry is a request to the provider, one after the other.
const MAX_ANSWERS: usize = 100;

fn resolved(id: Uuid, status: ResolveStatus, detail: Option<String>) -> ResolvedLink {
    ResolvedLink { id, status, detail }
}

fn no_edit() -> UpdateTransactionRequest {
    serde_json::from_value(serde_json::json!({})).expect("every field of an edit is optional")
}

/// How the choices of a saved transaction ended, for each provider they were stated for, and
/// after them what waits because nothing was stated.
pub async fn results(
    state: &AppState,
    transaction_id: Uuid,
    links: &[SplitLinkInput],
) -> ApiResult<Vec<SplitLinkResult>> {
    let found = repositories::split_link_review::outcomes(&state.db, transaction_id).await?;
    let stated = links.iter().map(|link| {
        let (expense_id, review) = found
            .iter()
            .find(|(provider_type, _, _)| *provider_type == link.provider_type)
            .map(|(_, expense_id, review)| (expense_id.clone(), review.as_ref()))
            .unwrap_or_default();
        let status = if expense_id.is_some() {
            SplitLinkStatus::Synced
        } else if link.action == SplitLinkAction::Local {
            SplitLinkStatus::Local
        } else {
            SplitLinkStatus::Waiting
        };
        SplitLinkResult {
            provider_type: link.provider_type,
            status,
            expense_id,
            detail: review
                .filter(|_| status == SplitLinkStatus::Waiting)
                .and_then(|review| review.detail.clone()),
        }
    });
    let waiting = found
        .iter()
        .filter_map(|(provider_type, expense_id, review)| {
            let review = review.as_ref()?;
            let was_stated = links.iter().any(|l| l.provider_type == *provider_type);
            (expense_id.is_none() && !was_stated).then(|| SplitLinkResult {
                provider_type: *provider_type,
                status: SplitLinkStatus::Waiting,
                expense_id: None,
                detail: review.detail.clone(),
            })
        });
    Ok(stated.chain(waiting).collect())
}

/// What a preview of a new transaction looks for.
pub fn row_for_create(request: &CreateTransactionRequest) -> SplitMatchRow {
    SplitMatchRow {
        key: String::new(),
        transaction_id: None,
        title: request.title.clone(),
        amount: request.amount.clone(),
        date: request.date,
        account_id: Some(request.account_id),
        splits: request.splits.clone().unwrap_or_default(),
        is_payment: request.payment.is_some(),
        paid_by_other: None,
    }
}

/// What a preview of something someone else paid looks for.
pub fn row_for_debt(request: &CreateDebtTransactionRequest) -> ApiResult<SplitMatchRow> {
    Ok(SplitMatchRow {
        key: String::new(),
        transaction_id: None,
        title: request.title.clone(),
        amount: money(request.amount)?,
        date: request.date,
        account_id: None,
        splits: Vec::new(),
        is_payment: false,
        paid_by_other: Some(PaidByOther {
            payer_person_id: request.payer_person_id,
            currency: request.currency,
            total_cost: request.total_cost.map(money).transpose()?,
            expense_participants: request.expense_participants.clone(),
        }),
    })
}

/// What a preview of a saved transaction looks for, as `edit` will leave it.
pub async fn row_for_edit(
    state: &AppState,
    transaction_id: Uuid,
    edit: &UpdateTransactionRequest,
) -> ApiResult<SplitMatchRow> {
    let pool = &state.db;
    let stored = repositories::transaction::find_by_id(pool, transaction_id)
        .await?
        .transaction;
    let mut row = SplitMatchRow {
        key: String::new(),
        transaction_id: Some(transaction_id),
        title: edit.title.clone().unwrap_or(stored.title),
        amount: edit.amount.clone().unwrap_or(stored.amount),
        date: edit.date.unwrap_or(stored.date),
        account_id: Some(edit.account_id.unwrap_or(stored.account_id)),
        splits: Vec::new(),
        is_payment: false,
        paid_by_other: None,
    };

    let metadata =
        repositories::debt_transaction_metadata::find_by_transaction_id(pool, transaction_id)
            .await?;
    if let Some(metadata) = metadata {
        let account = repositories::account::find_by_id(pool, stored.account_id).await?;
        let (total_cost, participants) = match &edit.expense_details {
            Some(details) => {
                if edit.amount.is_none() {
                    let payer_id = metadata.payer_person_id;
                    let people =
                        repositories::in_transaction(pool, "read_bill_people", move |conn| {
                            BillPeople::read_conn(conn, payer_id)
                        })
                        .await?;
                    let own = people
                        .own(&details.expense_participants)
                        .map_or("0", |own| own.owed_share.as_str());
                    let own = BigDecimal::from_str(own)
                        .map_err(|_| ApiError::Validation("Invalid owed_share".to_string()))?;
                    row.amount = -own.abs();
                }
                (
                    money(details.total_cost)?,
                    Some(details.expense_participants.clone()),
                )
            }
            None => (
                metadata.total_cost,
                metadata.expense_participants.and_then(|json| {
                    serde_json::from_value::<Vec<ExpenseParticipantInput>>(json).ok()
                }),
            ),
        };
        row.account_id = None;
        row.paid_by_other = Some(PaidByOther {
            payer_person_id: metadata.payer_person_id,
            currency: Some(account.currency),
            total_cost: Some(total_cost),
            expense_participants: participants,
        });
        return Ok(row);
    }

    row.is_payment = match &edit.payment {
        Some(payment) => payment.is_some(),
        None => {
            repositories::in_transaction(pool, "read payment", move |conn| {
                repositories::payment::exists_conn(conn, transaction_id)
            })
            .await?
        }
    };
    row.splits = match &edit.splits {
        Some(splits) => splits.clone(),
        None => repositories::transaction::list_splits_for_transaction(pool, transaction_id)
            .await?
            .into_iter()
            .map(|split| TransactionSplitInput {
                person_id: split.person_id,
                amount: split.amount.abs(),
            })
            .collect(),
    };
    Ok(row)
}

fn money(amount: f64) -> ApiResult<BigDecimal> {
    crate::utils::decimal::from_f64(amount)
}
