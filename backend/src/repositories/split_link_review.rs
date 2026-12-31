//! Choices about split links that are not carried out yet, or not made yet (#365).

use std::collections::{HashMap, HashSet};

use bigdecimal::BigDecimal;
use diesel::prelude::*;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::{ApiError, ApiResult},
    models::Transaction,
    models::split_link::{
        ReviewReason, SplitLinkAction, SplitLinkInput, SplitLinkReview, WaitingLink,
    },
    schema::{
        accounts, people, person_split_configs, split_link_reviews as t, split_providers,
        split_sync_records, transaction_splits, transactions,
    },
    services::external_writes::provider_name,
    services::split_comparison::is_between_people,
    types::{AccountType, CurrencyCode, SplitProviderType},
    utils::decimal::money_string,
};

/// A provider with somebody of this transaction's split on it.
struct Part {
    provider_type: SplitProviderType,
    split_ids: Vec<Uuid>,
    is_linked: bool,
}

fn parts_conn(conn: &mut PgConnection, transaction_id: Uuid) -> ApiResult<HashMap<Uuid, Part>> {
    let rows = transaction_splits::table
        .inner_join(
            person_split_configs::table
                .on(person_split_configs::person_id.eq(transaction_splits::person_id)),
        )
        .inner_join(
            split_providers::table
                .on(split_providers::id.eq(person_split_configs::split_provider_id)),
        )
        .filter(transaction_splits::transaction_id.eq(transaction_id))
        .select((
            split_providers::id,
            split_providers::provider_type,
            transaction_splits::id,
        ))
        .load::<(Uuid, SplitProviderType, Uuid)>(conn)?;
    let linked: HashSet<Uuid> = split_sync_records::table
        .inner_join(transaction_splits::table)
        .filter(transaction_splits::transaction_id.eq(transaction_id))
        .filter(split_sync_records::external_expense_id.is_not_null())
        .filter(split_sync_records::sync_status.ne("deleted"))
        .select(split_sync_records::split_provider_id)
        .load::<Uuid>(conn)?
        .into_iter()
        .collect();
    let mut parts: HashMap<Uuid, Part> = HashMap::new();
    for (provider_id, provider_type, split_id) in rows {
        parts
            .entry(provider_id)
            .or_insert_with(|| Part {
                provider_type,
                split_ids: Vec::new(),
                is_linked: linked.contains(&provider_id),
            })
            .split_ids
            .push(split_id);
    }
    Ok(parts)
}

/// Write down what to do with a transaction's split, in the database transaction that saves
/// it. A provider without a stated choice is asked about later, in Links to review. `None` is
/// an edit that states nothing: a choice made before it is then asked again.
pub fn store_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    transaction_id: Uuid,
    links: Option<&[SplitLinkInput]>,
) -> ApiResult<()> {
    let parts = parts_conn(conn, transaction_id)?;
    // An edit can take everybody of a provider out of the split.
    diesel::delete(
        t::table
            .filter(t::transaction_id.eq(transaction_id))
            .filter(t::split_provider_id.ne_all(parts.keys().copied().collect::<Vec<_>>())),
    )
    .execute(conn)?;
    let Some(links) = links else {
        diesel::update(
            t::table
                .filter(t::transaction_id.eq(transaction_id))
                .filter(t::choice.is_not_null()),
        )
        .set((
            t::choice.eq(None::<serde_json::Value>),
            t::reason.eq(ReviewReason::Changed.as_str()),
            t::detail.eq(None::<String>),
            t::attempted.eq(false),
        ))
        .execute(conn)?;
        return ask_unstated_conn(conn, user_id, transaction_id, &parts, &HashSet::new());
    };

    let mut stated = HashSet::new();
    for link in links {
        let name = provider_name(link.provider_type);
        if !stated.insert(link.provider_type) {
            return Err(ApiError::Validation(format!(
                "split_links has more than one choice for {name}"
            )));
        }
        let Some((provider_id, part)) = parts
            .iter()
            .find(|(_, part)| part.provider_type == link.provider_type)
        else {
            return Err(ApiError::Validation(format!(
                "Nobody in this split is connected to {name}"
            )));
        };
        if part.is_linked {
            return Err(ApiError::Conflict(format!(
                "This transaction is already linked to an expense on {name}"
            )));
        }

        let keep_local = link.action == SplitLinkAction::Local;
        diesel::update(
            transaction_splits::table.filter(transaction_splits::id.eq_any(&part.split_ids)),
        )
        .set(transaction_splits::sync_skipped.eq(keep_local))
        .execute(conn)?;
        diesel::delete(
            t::table
                .filter(t::transaction_id.eq(transaction_id))
                .filter(t::split_provider_id.eq(provider_id)),
        )
        .execute(conn)?;
        if keep_local {
            continue;
        }

        let choice = match link.action {
            SplitLinkAction::Review => None,
            _ => Some(serde_json::json!(link)),
        };
        // `check` turns a choice that could not be checked into a review of this kind.
        let reason = match (&choice, &link.seen) {
            (None, Some(_)) => ReviewReason::Unreachable,
            _ => ReviewReason::NotAsked,
        };
        diesel::insert_into(t::table)
            .values((
                t::user_id.eq(user_id),
                t::transaction_id.eq(transaction_id),
                t::split_provider_id.eq(provider_id),
                t::choice.eq(choice),
                t::reason.eq(reason.as_str()),
            ))
            .execute(conn)?;
    }
    ask_unstated_conn(conn, user_id, transaction_id, &parts, &stated)
}

/// List each provider nobody said anything about. Not one that has its expense, that it is
/// kept off, or that a push would be refused on because somebody is not on any provider.
fn ask_unstated_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    transaction_id: Uuid,
    parts: &HashMap<Uuid, Part>,
    stated: &HashSet<SplitProviderType>,
) -> ApiResult<()> {
    let open: Vec<(&Uuid, &Part)> = parts
        .iter()
        .filter(|(_, part)| !part.is_linked && !stated.contains(&part.provider_type))
        .collect();
    if open.is_empty() {
        return Ok(());
    }
    let (amount, account_type) = transactions::table
        .find(transaction_id)
        .inner_join(accounts::table)
        .select((transactions::amount, accounts::type_))
        .first::<(BigDecimal, AccountType)>(conn)?;
    let splits = transaction_splits::table
        .filter(transaction_splits::transaction_id.eq(transaction_id))
        .select((transaction_splits::id, transaction_splits::sync_skipped))
        .load::<(Uuid, bool)>(conn)?;
    let somebody_is_nowhere = splits
        .iter()
        .any(|(id, _)| parts.values().all(|part| !part.split_ids.contains(id)));
    let is_payment = super::payment::exists_conn(conn, transaction_id)?;
    if somebody_is_nowhere && !is_between_people(&amount, account_type, is_payment) {
        return Ok(());
    }
    for (provider_id, part) in open {
        let kept_here = splits
            .iter()
            .filter(|(id, _)| part.split_ids.contains(id))
            .all(|(_, skipped)| *skipped);
        if !kept_here {
            ask_conn(
                conn,
                user_id,
                transaction_id,
                *provider_id,
                ReviewReason::NotAsked,
                None,
            )?;
        }
    }
    Ok(())
}

/// List it, unless it is listed already: what is known about it stays.
fn ask_conn(
    conn: &mut PgConnection,
    user_id: Uuid,
    transaction_id: Uuid,
    split_provider_id: Uuid,
    reason: ReviewReason,
    detail: Option<&str>,
) -> ApiResult<()> {
    diesel::insert_into(t::table)
        .values((
            t::user_id.eq(user_id),
            t::transaction_id.eq(transaction_id),
            t::split_provider_id.eq(split_provider_id),
            t::reason.eq(reason.as_str()),
            t::detail.eq(detail),
        ))
        .on_conflict((t::transaction_id, t::split_provider_id))
        .do_nothing()
        .execute(conn)?;
    Ok(())
}

/// Ask what to do with this split on one provider.
pub fn ask(
    pool: &DbPool,
    user_id: Uuid,
    transaction_id: Uuid,
    split_provider_id: Uuid,
    reason: ReviewReason,
    detail: Option<&str>,
) -> ApiResult<()> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;
    ask_conn(
        &mut conn,
        user_id,
        transaction_id,
        split_provider_id,
        reason,
        detail,
    )
}

pub fn find(
    pool: &DbPool,
    transaction_id: Uuid,
    split_provider_id: Uuid,
) -> ApiResult<Option<SplitLinkReview>> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;
    Ok(t::table
        .filter(t::transaction_id.eq(transaction_id))
        .filter(t::split_provider_id.eq(split_provider_id))
        .select(SplitLinkReview::as_select())
        .first(&mut conn)
        .optional()?)
}

/// Its choice is carried out, or no longer needed.
pub fn delete_conn(
    conn: &mut PgConnection,
    transaction_id: Uuid,
    split_provider_id: Uuid,
) -> ApiResult<()> {
    diesel::delete(
        t::table
            .filter(t::transaction_id.eq(transaction_id))
            .filter(t::split_provider_id.eq(split_provider_id)),
    )
    .execute(conn)?;
    Ok(())
}

pub fn delete(pool: &DbPool, transaction_id: Uuid, split_provider_id: Uuid) -> ApiResult<()> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;
    delete_conn(&mut conn, transaction_id, split_provider_id)
}

/// Carrying out the choice failed. It is kept, so that it can be tried again.
pub fn mark_failed(pool: &DbPool, id: Uuid, detail: &str) -> ApiResult<()> {
    let mut conn = pool.get().map_err(|e| {
        tracing::error!("Failed to get DB connection: {}", e);
        ApiError::Internal
    })?;
    diesel::update(t::table.find(id))
        .set((
            t::reason.eq(ReviewReason::LinkFailed.as_str()),
            t::detail.eq(detail),
            t::attempted.eq(true),
        ))
        .execute(&mut conn)?;
    Ok(())
}

/// Each provider of this transaction's split: `(provider, linked, kept here, the review)`.
#[allow(clippy::type_complexity)]
pub async fn outcomes(
    pool: &DbPool,
    transaction_id: Uuid,
) -> ApiResult<Vec<(SplitProviderType, Option<String>, Option<SplitLinkReview>)>> {
    super::in_transaction(pool, "read split link outcomes", move |conn| {
        let mut found = Vec::new();
        for (provider_id, part) in parts_conn(conn, transaction_id)? {
            let expense_id = split_sync_records::table
                .filter(split_sync_records::transaction_split_id.eq_any(&part.split_ids))
                .filter(split_sync_records::split_provider_id.eq(provider_id))
                .filter(split_sync_records::sync_status.ne("deleted"))
                .filter(split_sync_records::external_expense_id.is_not_null())
                .select(split_sync_records::external_expense_id)
                .first::<Option<String>>(conn)
                .optional()?
                .flatten();
            let review = t::table
                .filter(t::transaction_id.eq(transaction_id))
                .filter(t::split_provider_id.eq(provider_id))
                .select(SplitLinkReview::as_select())
                .first(conn)
                .optional()?;
            found.push((part.provider_type, expense_id, review));
        }
        Ok(found)
    })
    .await
}

/// Everything that waits for this user, oldest transaction first. Not what is in the trash,
/// and not what got its expense some other way.
pub async fn list_waiting(pool: &DbPool, user_id: Uuid) -> ApiResult<Vec<WaitingLink>> {
    super::in_transaction(pool, "list waiting split links", move |conn| {
        let rows = t::table
            .inner_join(transactions::table.on(transactions::id.eq(t::transaction_id)))
            .inner_join(accounts::table.on(accounts::id.eq(transactions::account_id)))
            .filter(t::user_id.eq(user_id))
            .filter(transactions::is_deleted.eq(false))
            .order((transactions::date, transactions::id, t::split_provider_id))
            .select((
                SplitLinkReview::as_select(),
                Transaction::as_select(),
                (accounts::name, accounts::currency, accounts::type_),
            ))
            .load::<(
                SplitLinkReview,
                Transaction,
                (String, CurrencyCode, AccountType),
            )>(conn)?;
        let mut waiting = Vec::with_capacity(rows.len());
        for (review, transaction, (account_name, currency, account_type)) in rows {
            let mut parts = parts_conn(conn, transaction.id)?;
            let Some(part) = parts
                .remove(&review.split_provider_id)
                .filter(|part| !part.is_linked)
            else {
                continue;
            };
            let people = transaction_splits::table
                .inner_join(people::table)
                .filter(transaction_splits::id.eq_any(&part.split_ids))
                .order(people::name)
                .select(people::name)
                .load::<String>(conn)?;
            waiting.push(WaitingLink {
                id: review.id,
                transaction_id: transaction.id,
                title: transaction.title,
                amount: money_string(&transaction.amount),
                currency,
                date: transaction.date,
                account_name,
                is_debt: account_type == AccountType::Debt,
                provider_type: part.provider_type,
                reason: review.reason,
                detail: review.detail,
                people,
            });
        }
        Ok(waiting)
    })
    .await
}

/// Without the transactions that only wait for an answer: syncing them does nothing.
pub async fn without_unanswered(pool: &DbPool, transaction_ids: Vec<Uuid>) -> ApiResult<Vec<Uuid>> {
    if transaction_ids.is_empty() {
        return Ok(transaction_ids);
    }
    super::in_transaction(pool, "find split links to carry out", move |conn| {
        let mut answered: HashMap<Uuid, bool> = HashMap::new();
        for (id, has_choice) in t::table
            .filter(t::transaction_id.eq_any(&transaction_ids))
            .select((t::transaction_id, t::choice.is_not_null()))
            .load::<(Uuid, bool)>(conn)?
        {
            *answered.entry(id).or_default() |= has_choice;
        }
        Ok(transaction_ids
            .into_iter()
            .filter(|id| answered.get(id) != Some(&false))
            .collect())
    })
    .await
}
