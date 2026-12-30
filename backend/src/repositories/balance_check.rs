//! What a balance check reads: people's splits, and which expenses they are linked to.

use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use uuid::Uuid;

use super::in_transaction;
use crate::{
    DbPool,
    errors::ApiError,
    schema::{accounts, split_sync_records, transaction_splits, transactions},
    types::CurrencyCode,
};

/// A split that counts towards a person's balance, in its account's currency.
#[derive(Debug, Clone, Queryable)]
pub struct PersonSplit {
    pub person_id: Uuid,
    pub transaction_id: Uuid,
    pub title: String,
    pub date: DateTime<Utc>,
    pub amount: BigDecimal,
    pub sync_skipped: bool,
    pub currency: CurrencyCode,
}

/// A transaction's sync record on one provider.
#[derive(Debug, Clone, Queryable)]
pub struct ExpenseLink {
    pub transaction_id: Uuid,
    pub title: String,
    pub date: DateTime<Utc>,
    /// The transaction is in the trash
    pub is_deleted: bool,
    pub external_expense_id: Option<String>,
    pub sync_status: String,
    pub last_error: Option<String>,
}

/// The splits of these people, without those of deleted transactions.
pub async fn list_splits(
    pool: &DbPool,
    person_ids: Vec<Uuid>,
) -> Result<Vec<PersonSplit>, ApiError> {
    in_transaction(pool, "list splits for a balance check", move |conn| {
        Ok(transaction_splits::table
            .inner_join(transactions::table.inner_join(accounts::table))
            .filter(transaction_splits::person_id.eq_any(person_ids))
            .filter(transactions::is_deleted.eq(false))
            .order((transactions::date.desc(), transaction_splits::id.asc()))
            .select((
                transaction_splits::person_id,
                transactions::id,
                transactions::title,
                transactions::date,
                transaction_splits::amount,
                transaction_splits::sync_skipped,
                accounts::currency,
            ))
            .load(conn)?)
    })
    .await
}

/// Every sync record on a provider: `(of splits that exist, released)`. A released record is
/// what a transaction leaves behind when it stops being split, until its expense is deleted.
pub async fn list_links(
    pool: &DbPool,
    split_provider_id: Uuid,
) -> Result<(Vec<ExpenseLink>, Vec<ExpenseLink>), ApiError> {
    let columns = (
        transactions::id,
        transactions::title,
        transactions::date,
        transactions::is_deleted,
        split_sync_records::external_expense_id,
        split_sync_records::sync_status,
        split_sync_records::last_error,
    );
    in_transaction(pool, "list links for a balance check", move |conn| {
        let current = split_sync_records::table
            .inner_join(transaction_splits::table.inner_join(transactions::table))
            .filter(split_sync_records::split_provider_id.eq(split_provider_id))
            .order(split_sync_records::created_at.asc())
            .select(columns)
            .load(conn)?;
        let released =
            split_sync_records::table
                .inner_join(transactions::table.on(
                    split_sync_records::released_transaction_id.eq(transactions::id.nullable()),
                ))
                .filter(split_sync_records::split_provider_id.eq(split_provider_id))
                .order(split_sync_records::created_at.asc())
                .select(columns)
                .load(conn)?;
        Ok((current, released))
    })
    .await
}
