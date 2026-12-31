use diesel::pg::Pg;
use diesel::prelude::*;
use diesel::sql_types::Bool;
use std::collections::HashSet;
use uuid::Uuid;

use crate::DbPool;
use crate::errors::{ApiError, ApiResult};
use crate::models::split_sync_record::{
    NewSplitSyncRecord, SplitSyncRecord, SyncStatus, UpdateSplitSyncRecord,
};
use crate::schema::split_sync_records;

/// Records belonging to `user_id`: whoever owns the split's transaction, or the
/// transaction a released record came from (#109).
fn owned_by(
    user_id: Uuid,
) -> Box<dyn BoxableExpression<split_sync_records::table, Pg, SqlType = Bool>> {
    use crate::schema::{transaction_splits, transactions};
    use diesel::dsl::exists;

    let through_split = exists(
        transaction_splits::table
            .inner_join(transactions::table)
            .filter(
                transaction_splits::id
                    .nullable()
                    .eq(split_sync_records::transaction_split_id),
            )
            .filter(transactions::user_id.eq(user_id)),
    );
    let through_release = exists(
        transactions::table
            .filter(
                transactions::id
                    .nullable()
                    .eq(split_sync_records::released_transaction_id),
            )
            .filter(transactions::user_id.eq(user_id)),
    );
    Box::new(through_split.or(through_release))
}

/// How a create on the provider ended, for [`SplitSyncRecordRepository::record_create`].
pub enum CreateOutcome {
    Created {
        external_expense_id: String,
        /// The provider group it was filed in. `None` = no group.
        external_group_id: Option<String>,
    },
    Failed {
        reason: String,
        /// What was sent, when the provider may have saved it all the same (#240, #261).
        unconfirmed: Option<serde_json::Value>,
    },
}

/// Repository for split sync record database operations
pub struct SplitSyncRecordRepository;

impl SplitSyncRecordRepository {
    /// Find sync record by transaction split ID and provider ID
    pub fn find_by_split_and_provider(
        pool: &DbPool,
        transaction_split_id: Uuid,
        split_provider_id: Uuid,
    ) -> ApiResult<Option<SplitSyncRecord>> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let record = split_sync_records::table
            .filter(split_sync_records::transaction_split_id.eq(transaction_split_id))
            .filter(split_sync_records::split_provider_id.eq(split_provider_id))
            .first::<SplitSyncRecord>(&mut conn)
            .optional()?;

        Ok(record)
    }

    /// Find all sync records for a transaction split
    pub fn find_by_split_id(
        pool: &DbPool,
        transaction_split_id: Uuid,
    ) -> ApiResult<Vec<SplitSyncRecord>> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let records = split_sync_records::table
            .filter(split_sync_records::transaction_split_id.eq(transaction_split_id))
            .load::<SplitSyncRecord>(&mut conn)?;

        Ok(records)
    }

    /// Find all sync records for a transaction (across all splits)
    pub fn find_by_transaction_id(
        pool: &DbPool,
        transaction_id: Uuid,
    ) -> ApiResult<Vec<SplitSyncRecord>> {
        use crate::schema::transaction_splits;

        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let records = split_sync_records::table
            .inner_join(transaction_splits::table)
            .filter(transaction_splits::transaction_id.eq(transaction_id))
            .select(SplitSyncRecord::as_select())
            .load::<SplitSyncRecord>(&mut conn)?;

        Ok(records)
    }

    /// Expenses that trashed transactions still have, or may have, on a provider, as
    /// `(transaction, record)` with one record per expense.
    ///
    /// A record that isn't `deleted` counts when it names an expense or its create got no
    /// answer (#240). A push that was refused before anything was sent left nothing there.
    /// Released records (#109) count too: the split is gone, their expense may not be.
    pub fn find_remaining_expenses(
        pool: &DbPool,
        transaction_ids: &[Uuid],
    ) -> ApiResult<Vec<(Uuid, SplitSyncRecord)>> {
        use crate::schema::transaction_splits;

        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let mut found = split_sync_records::table
            .inner_join(transaction_splits::table)
            .filter(transaction_splits::transaction_id.eq_any(transaction_ids))
            .filter(split_sync_records::sync_status.ne(SyncStatus::Deleted.as_str()))
            .filter(
                split_sync_records::external_expense_id
                    .is_not_null()
                    .or(split_sync_records::create_unconfirmed),
            )
            .order((split_sync_records::created_at, split_sync_records::id))
            .select((
                transaction_splits::transaction_id,
                SplitSyncRecord::as_select(),
            ))
            .load::<(Uuid, SplitSyncRecord)>(&mut conn)?;

        let released = split_sync_records::table
            .filter(split_sync_records::released_transaction_id.eq_any(transaction_ids))
            .filter(split_sync_records::sync_status.ne(SyncStatus::Deleted.as_str()))
            .filter(
                split_sync_records::external_expense_id
                    .is_not_null()
                    .or(split_sync_records::create_unconfirmed),
            )
            .order((split_sync_records::created_at, split_sync_records::id))
            .select(SplitSyncRecord::as_select())
            .load::<SplitSyncRecord>(&mut conn)?;
        found.extend(
            released
                .into_iter()
                .filter_map(|record| Some((record.released_transaction_id?, record))),
        );

        // Every split of one expense has its own record.
        let mut seen = HashSet::new();
        found.retain(|(transaction_id, record)| {
            seen.insert((
                *transaction_id,
                record.split_provider_id,
                record.external_expense_id.clone(),
            ))
        });
        Ok(found)
    }

    /// Find sync record by ID
    pub fn find_by_id(pool: &DbPool, id: Uuid) -> ApiResult<Option<SplitSyncRecord>> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let record = split_sync_records::table
            .find(id)
            .first::<SplitSyncRecord>(&mut conn)
            .optional()?;

        Ok(record)
    }

    /// A split's sync records, or none when the split belongs to another user.
    pub fn find_by_split_id_for_user(
        pool: &DbPool,
        transaction_split_id: Uuid,
        user_id: Uuid,
    ) -> ApiResult<Vec<SplitSyncRecord>> {
        use crate::schema::{transaction_splits, transactions};

        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let records = split_sync_records::table
            .inner_join(transaction_splits::table.inner_join(transactions::table))
            .filter(split_sync_records::transaction_split_id.eq(transaction_split_id))
            .filter(transactions::user_id.eq(user_id))
            .select(SplitSyncRecord::as_select())
            .load::<SplitSyncRecord>(&mut conn)?;

        Ok(records)
    }

    /// Refuse a sync record that doesn't exist or belongs to another user, with the same
    /// error for both.
    pub fn ensure_owned(pool: &DbPool, id: Uuid, user_id: Uuid) -> ApiResult<()> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        split_sync_records::table
            .find(id)
            .filter(owned_by(user_id))
            .select(split_sync_records::id)
            .first::<Uuid>(&mut conn)
            .optional()?
            .map(|_| ())
            .ok_or_else(|| ApiError::NotFound("Sync record not found".to_string()))
    }

    /// Create a new sync record
    pub fn create(pool: &DbPool, new_record: NewSplitSyncRecord) -> ApiResult<SplitSyncRecord> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let record = diesel::insert_into(split_sync_records::table)
            .values(&new_record)
            .get_result::<SplitSyncRecord>(&mut conn)?;

        Ok(record)
    }

    /// Update a sync record. Fields left `None` keep their stored value, except
    /// `last_error`: it describes the status, so a write that sets `sync_status` writes
    /// it as given and `None` clears the reason of an earlier failure (#146).
    pub fn update(
        pool: &DbPool,
        id: Uuid,
        update: UpdateSplitSyncRecord,
    ) -> ApiResult<SplitSyncRecord> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let writes_error = update.sync_status.is_some() || update.last_error.is_some();

        let record = diesel::update(split_sync_records::table.find(id))
            .set((
                update
                    .external_expense_id
                    .map(|v| split_sync_records::external_expense_id.eq(v)),
                update
                    .sync_status
                    .map(|v| split_sync_records::sync_status.eq(v)),
                update
                    .last_sync_at
                    .map(|v| split_sync_records::last_sync_at.eq(v)),
                writes_error.then(|| split_sync_records::last_error.eq(update.last_error)),
                update
                    .retry_count
                    .map(|v| split_sync_records::retry_count.eq(v)),
                split_sync_records::updated_at.eq(diesel::dsl::now),
            ))
            .get_result::<SplitSyncRecord>(&mut conn)?;

        Ok(record)
    }

    /// Delete a sync record
    pub fn delete(pool: &DbPool, id: Uuid) -> ApiResult<()> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        diesel::delete(split_sync_records::table.find(id)).execute(&mut conn)?;

        Ok(())
    }

    /// Set the status of several records in ONE statement, so every record that points
    /// at the same remote expense moves together and none is left behind.
    ///
    /// `last_error` is written as given (`None` clears it). On a `failed` status the
    /// attempt counter goes up by one; otherwise it is left alone.
    pub fn set_status_for_ids(
        pool: &DbPool,
        ids: &[Uuid],
        status: SyncStatus,
        last_error: Option<String>,
    ) -> ApiResult<usize> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let bump = i32::from(status == SyncStatus::Failed);
        let count =
            diesel::update(split_sync_records::table.filter(split_sync_records::id.eq_any(ids)))
                .set((
                    split_sync_records::sync_status.eq(status.as_str()),
                    split_sync_records::last_error.eq(last_error),
                    split_sync_records::last_sync_at.eq(diesel::dsl::now),
                    split_sync_records::retry_count.eq(split_sync_records::retry_count + bump),
                    split_sync_records::updated_at.eq(diesel::dsl::now),
                ))
                .execute(&mut conn)?;

        Ok(count)
    }

    /// Re-point several records at a different remote expense (or at none) in ONE
    /// statement.
    ///
    /// Used when a provider cannot undelete and a restore had to create a new expense:
    /// every record that pointed at the deleted expense moves to the new id together,
    /// and a failed re-create clears the id so no record is left pointing at an
    /// expense that no longer exists.
    pub fn repoint_ids(
        pool: &DbPool,
        ids: &[Uuid],
        external_expense_id: Option<String>,
        status: SyncStatus,
        last_error: Option<String>,
    ) -> ApiResult<usize> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let bump = i32::from(status == SyncStatus::Failed);
        let count =
            diesel::update(split_sync_records::table.filter(split_sync_records::id.eq_any(ids)))
                .set((
                    split_sync_records::external_expense_id.eq(external_expense_id),
                    split_sync_records::sync_status.eq(status.as_str()),
                    split_sync_records::last_error.eq(last_error),
                    split_sync_records::last_sync_at.eq(diesel::dsl::now),
                    split_sync_records::retry_count.eq(split_sync_records::retry_count + bump),
                    split_sync_records::updated_at.eq(diesel::dsl::now),
                ))
                .execute(&mut conn)?;

        Ok(count)
    }

    /// Find a user's sync records by external expense ID
    ///
    /// Used for idempotency checks — to see if the user already linked a local
    /// transaction to a given external expense. Everyone on an expense shares its id,
    /// so another user's record for it is never returned (#231).
    pub fn find_by_external_expense_id(
        pool: &DbPool,
        user_id: Uuid,
        external_expense_id: &str,
    ) -> ApiResult<Vec<SplitSyncRecord>> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let records = split_sync_records::table
            .filter(split_sync_records::external_expense_id.eq(external_expense_id))
            .filter(owned_by(user_id))
            .load::<SplitSyncRecord>(&mut conn)?;

        Ok(records)
    }

    /// Find external expense IDs that are already linked to a transaction **other**
    /// than `transaction_id`, for a single provider.
    ///
    /// This is the outbound mirror of the inbound idempotency guard in
    /// `SplitSyncService::sync_external_expense`: one external expense may back at most
    /// one local transaction. The matcher uses this to drop candidate expenses another
    /// transaction has already claimed.
    ///
    /// The transaction's **own** linked expense is deliberately NOT returned, so that
    /// re-syncing an edited transaction still resolves to the expense it already owns.
    pub fn find_expense_ids_linked_to_other_transactions(
        pool: &DbPool,
        transaction_id: Uuid,
        split_provider_id: Uuid,
    ) -> ApiResult<HashSet<String>> {
        use crate::schema::transaction_splits;

        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let ids = split_sync_records::table
            .inner_join(transaction_splits::table)
            .filter(split_sync_records::split_provider_id.eq(split_provider_id))
            .filter(split_sync_records::external_expense_id.is_not_null())
            .filter(transaction_splits::transaction_id.ne(transaction_id))
            .select(split_sync_records::external_expense_id)
            .load::<Option<String>>(&mut conn)?;

        // An expense another transaction RELEASED is waiting to be deleted (#109), so it
        // must not be offered to this one either: linking it and then having the
        // release delete it would take this transaction's expense with it.
        let released = split_sync_records::table
            .filter(split_sync_records::split_provider_id.eq(split_provider_id))
            .filter(split_sync_records::external_expense_id.is_not_null())
            .filter(split_sync_records::released_transaction_id.is_not_null())
            .filter(split_sync_records::released_transaction_id.ne(transaction_id))
            .select(split_sync_records::external_expense_id)
            .load::<Option<String>>(&mut conn)?;

        Ok(ids.into_iter().chain(released).flatten().collect())
    }

    /// Detach records from their split rows and anchor them on the transaction, in the
    /// caller's database transaction, so deleting the split rows does not cascade them
    /// away (#109). Each becomes a pending release: the remote expense it points at is
    /// deleted after the local edit commits.
    pub fn release_ids_conn(
        conn: &mut diesel::PgConnection,
        ids: &[Uuid],
        transaction_id: Uuid,
    ) -> ApiResult<usize> {
        Ok(
            diesel::update(split_sync_records::table.filter(split_sync_records::id.eq_any(ids)))
                .set((
                    split_sync_records::transaction_split_id.eq(None::<Uuid>),
                    split_sync_records::released_transaction_id.eq(Some(transaction_id)),
                    split_sync_records::sync_status.eq(SyncStatus::Pending.as_str()),
                    split_sync_records::last_error.eq(None::<String>),
                    split_sync_records::updated_at.eq(diesel::dsl::now),
                ))
                .execute(conn)?,
        )
    }

    /// Released records for a transaction that still have a remote expense to delete.
    pub fn find_released_by_transaction_id(
        pool: &DbPool,
        transaction_id: Uuid,
    ) -> ApiResult<Vec<SplitSyncRecord>> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        Ok(split_sync_records::table
            .filter(split_sync_records::released_transaction_id.eq(transaction_id))
            .filter(split_sync_records::sync_status.ne(SyncStatus::Deleted.as_str()))
            .load::<SplitSyncRecord>(&mut conn)?)
    }

    /// Whether any record still ATTACHED to a split row links this expense, i.e. some
    /// transaction is using it again. A released record must never delete it then.
    pub fn is_expense_linked_to_a_split(
        pool: &DbPool,
        split_provider_id: Uuid,
        external_expense_id: &str,
    ) -> ApiResult<bool> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let count: i64 = split_sync_records::table
            .filter(split_sync_records::split_provider_id.eq(split_provider_id))
            .filter(split_sync_records::external_expense_id.eq(external_expense_id))
            .filter(split_sync_records::transaction_split_id.is_not_null())
            .count()
            .get_result(&mut conn)?;

        Ok(count > 0)
    }

    /// Record which provider group the expense now sits in, for several records at
    /// once (`None` = pushed with no group). Read back by the next push to decide
    /// whether clearing a split group has to move the expense out (#111).
    pub fn set_external_group_for_ids(
        pool: &DbPool,
        ids: &[Uuid],
        external_group_id: Option<String>,
    ) -> ApiResult<usize> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        Ok(
            diesel::update(split_sync_records::table.filter(split_sync_records::id.eq_any(ids)))
                .set(split_sync_records::external_group_id.eq(external_group_id))
                .execute(&mut conn)?,
        )
    }

    /// Link these splits to an expense that is on the provider already, and drop the choice
    /// that asked for it. `false` when an edit removed the splits meanwhile.
    ///
    /// An expense another transaction has is refused by the database (#126).
    pub fn record_link(
        pool: &DbPool,
        transaction_id: Uuid,
        split_ids: &[Uuid],
        split_provider_id: Uuid,
        external_expense_id: &str,
    ) -> ApiResult<bool> {
        use crate::schema::{transaction_splits, transactions};

        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;
        conn.transaction(|conn| {
            transactions::table
                .find(transaction_id)
                .select(transactions::id)
                .for_update()
                .first::<Uuid>(conn)?;
            let remaining = transaction_splits::table
                .filter(transaction_splits::id.eq_any(split_ids))
                .select(transaction_splits::id)
                .load::<Uuid>(conn)?;
            for split_id in &remaining {
                Self::upsert_for_split_and_provider_conn(
                    conn,
                    NewSplitSyncRecord {
                        transaction_split_id: *split_id,
                        split_provider_id,
                        external_expense_id: Some(external_expense_id.to_string()),
                        sync_status: SyncStatus::Synced.as_str().to_string(),
                        last_sync_at: Some(chrono::Utc::now()),
                        last_error: None,
                        retry_count: 0,
                    },
                )?;
            }
            super::split_link_review::delete_conn(conn, transaction_id, split_provider_id)?;
            Ok(!remaining.is_empty())
        })
    }

    /// Record how a create for these splits ended, on the splits that still exist.
    ///
    /// An edit does not wait for a running create, so it can remove all of them meanwhile
    /// (#272). It saw no record and released nothing. If the provider has the expense, or
    /// may have it, it is then recorded as released by the transaction. That record is
    /// returned and its expense must be deleted.
    ///
    /// Holds the transaction's row lock, as an edit does, so the edit either sees these
    /// records or has already removed the splits.
    pub fn record_create(
        pool: &DbPool,
        transaction_id: Uuid,
        split_ids: &[Uuid],
        split_provider_id: Uuid,
        outcome: CreateOutcome,
        retry_count: i32,
    ) -> ApiResult<Option<SplitSyncRecord>> {
        use crate::schema::{transaction_splits, transactions};

        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        // `None` in the outer option leaves what an existing record has.
        let (status, expense_id, group_id, last_error, unconfirmed) = match outcome {
            CreateOutcome::Created {
                external_expense_id,
                external_group_id,
            } => (
                SyncStatus::Synced,
                Some(external_expense_id),
                Some(external_group_id),
                None,
                None,
            ),
            CreateOutcome::Failed {
                reason,
                unconfirmed,
            } => (SyncStatus::Failed, None, None, Some(reason), unconfirmed),
        };

        conn.transaction(|conn| {
            transactions::table
                .find(transaction_id)
                .select(transactions::id)
                .for_update()
                .first::<Uuid>(conn)?;
            let remaining = transaction_splits::table
                .filter(transaction_splits::id.eq_any(split_ids))
                .select(transaction_splits::id)
                .load::<Uuid>(conn)?;

            let values = (
                split_sync_records::split_provider_id.eq(split_provider_id),
                split_sync_records::external_expense_id.eq(&expense_id),
                split_sync_records::external_group_id.eq(group_id.clone().flatten()),
                split_sync_records::sync_status.eq(status.as_str()),
                split_sync_records::last_sync_at.eq(diesel::dsl::now),
                split_sync_records::last_error.eq(&last_error),
                split_sync_records::retry_count.eq(retry_count),
                split_sync_records::create_unconfirmed.eq(unconfirmed.is_some()),
                split_sync_records::unconfirmed_create.eq(&unconfirmed),
            );

            if remaining.is_empty() {
                if expense_id.is_none() && unconfirmed.is_none() {
                    return Ok(None);
                }
                let released = diesel::insert_into(split_sync_records::table)
                    .values((
                        split_sync_records::released_transaction_id.eq(transaction_id),
                        values,
                    ))
                    .get_result::<SplitSyncRecord>(conn)?;
                return Ok(Some(released));
            }

            for split_id in remaining {
                diesel::insert_into(split_sync_records::table)
                    .values((
                        split_sync_records::transaction_split_id.eq(split_id),
                        values.clone(),
                    ))
                    .on_conflict((
                        split_sync_records::transaction_split_id,
                        split_sync_records::split_provider_id,
                    ))
                    .do_update()
                    .set((
                        expense_id
                            .as_ref()
                            .map(|id| split_sync_records::external_expense_id.eq(id)),
                        group_id
                            .clone()
                            .map(|id| split_sync_records::external_group_id.eq(id)),
                        split_sync_records::sync_status.eq(status.as_str()),
                        split_sync_records::last_sync_at.eq(diesel::dsl::now),
                        split_sync_records::last_error.eq(&last_error),
                        split_sync_records::retry_count.eq(retry_count),
                        unconfirmed.as_ref().map(|request| {
                            (
                                split_sync_records::create_unconfirmed.eq(true),
                                split_sync_records::unconfirmed_create.eq(Some(request)),
                            )
                        }),
                        split_sync_records::updated_at.eq(diesel::dsl::now),
                    ))
                    .execute(conn)?;
            }
            Ok(None)
        })
    }

    /// The provider was searched and has no expense from the create without an answer.
    pub fn clear_create_unconfirmed(pool: &DbPool, ids: &[Uuid]) -> ApiResult<usize> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        Ok(
            diesel::update(split_sync_records::table.filter(split_sync_records::id.eq_any(ids)))
                .set((
                    split_sync_records::create_unconfirmed.eq(false),
                    split_sync_records::unconfirmed_create.eq(None::<serde_json::Value>),
                ))
                .execute(&mut conn)?,
        )
    }

    /// Connection-scoped [`Self::set_external_group_for_ids`] for one record.
    pub fn set_external_group_conn(
        conn: &mut diesel::PgConnection,
        id: Uuid,
        external_group_id: Option<String>,
    ) -> ApiResult<usize> {
        Ok(diesel::update(split_sync_records::table.find(id))
            .set(split_sync_records::external_group_id.eq(external_group_id))
            .execute(conn)?)
    }

    /// Delete all sync records for a transaction split
    pub fn delete_by_split_id(pool: &DbPool, transaction_split_id: Uuid) -> ApiResult<usize> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let count = diesel::delete(
            split_sync_records::table
                .filter(split_sync_records::transaction_split_id.eq(transaction_split_id)),
        )
        .execute(&mut conn)?;

        Ok(count)
    }

    /// Find all failed sync records for retry
    // ---- Connection-scoped variants, for composing writes in one transaction ----

    pub fn find_by_split_id_conn(
        conn: &mut diesel::PgConnection,
        transaction_split_id: Uuid,
    ) -> ApiResult<Vec<SplitSyncRecord>> {
        Ok(split_sync_records::table
            .filter(split_sync_records::transaction_split_id.eq(transaction_split_id))
            .load::<SplitSyncRecord>(conn)?)
    }

    pub fn find_by_split_and_provider_conn(
        conn: &mut diesel::PgConnection,
        transaction_split_id: Uuid,
        split_provider_id: Uuid,
    ) -> ApiResult<Option<SplitSyncRecord>> {
        Ok(split_sync_records::table
            .filter(split_sync_records::transaction_split_id.eq(transaction_split_id))
            .filter(split_sync_records::split_provider_id.eq(split_provider_id))
            .first::<SplitSyncRecord>(conn)
            .optional()?)
    }

    /// Insert, or update the existing row for the same `(split, provider)` pair.
    ///
    /// `split_sync_records` carries `UNIQUE(transaction_split_id, split_provider_id)`, so a
    /// plain insert on a pair that already has a row raises a unique violation — which, now
    /// that `UniqueViolation` maps to 409, would surface to the caller as "that already
    /// exists" on an ordinary group change and roll the whole edit back.
    ///
    /// The carry-forward needs insert-or-update rather than insert: the anchor row may
    /// already hold a record for this provider (including one whose `external_expense_id`
    /// is NULL, the shape a refused or failed push leaves behind), and the point of the
    /// carry-forward is to make that row point at the surviving expense.
    pub fn upsert_for_split_and_provider_conn(
        conn: &mut diesel::PgConnection,
        new_record: NewSplitSyncRecord,
    ) -> ApiResult<SplitSyncRecord> {
        Ok(diesel::insert_into(split_sync_records::table)
            .values(&new_record)
            .on_conflict((
                split_sync_records::transaction_split_id,
                split_sync_records::split_provider_id,
            ))
            .do_update()
            .set((
                split_sync_records::external_expense_id.eq(&new_record.external_expense_id),
                split_sync_records::sync_status.eq(&new_record.sync_status),
                split_sync_records::last_sync_at.eq(new_record.last_sync_at),
                split_sync_records::last_error.eq(&new_record.last_error),
                split_sync_records::retry_count.eq(new_record.retry_count),
            ))
            .get_result::<SplitSyncRecord>(conn)?)
    }

    pub fn find_failed_records(
        pool: &DbPool,
        max_retry_count: i32,
    ) -> ApiResult<Vec<SplitSyncRecord>> {
        let mut conn = pool.get().map_err(|e| {
            tracing::error!("Failed to get DB connection: {}", e);
            ApiError::Internal
        })?;

        let records = split_sync_records::table
            .filter(split_sync_records::sync_status.eq("failed"))
            .filter(split_sync_records::retry_count.lt(max_retry_count))
            .load::<SplitSyncRecord>(&mut conn)?;

        Ok(records)
    }
}
