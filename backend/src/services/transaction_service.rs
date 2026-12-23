use bigdecimal::BigDecimal;
use chrono::{DateTime, Duration, Utc};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;
use validator::Validate;

use crate::repositories::split_sync_record::SplitSyncRecordRepository;
use crate::{
    DbPool,
    config::Config,
    errors::ApiError,
    models::{
        BankSyncMetadata, CreateTransactionRequest, NewTransaction, NewTransactionSplit,
        TransactionFilter, TransactionResponse, UpdateTransactionRequest,
    },
    repositories,
};

/// Compute the date when a soft-deleted transaction will be permanently purged.
///
/// Returns `deleted_at + retention_days` using the configured retention period.
fn compute_permanent_delete_at(deleted_at: DateTime<Utc>, retention_days: i64) -> DateTime<Utc> {
    deleted_at + Duration::days(retention_days)
}

/// Read the soft-delete retention days from the application configuration.
///
/// Falls back to 30 days if the config cannot be loaded.
fn get_retention_days() -> i64 {
    Config::from_env()
        .map(|c| c.soft_delete_retention_days)
        .unwrap_or(30)
}

/// Verify a split group belongs to `user_id` and return its member person ids.
///
/// Ordered by `created_at` for stability. Note that `set_members` inserts every row in
/// one statement, so members routinely share a `created_at` and the order within a
/// group is not actually guaranteed. That is harmless while every derived share is
/// equal; it would matter the moment shares stop being equal (per-member weights).
async fn resolve_group_members(
    pool: &DbPool,
    user_id: Uuid,
    group_id: Uuid,
) -> Result<Vec<Uuid>, ApiError> {
    let group = repositories::split_group::find_by_id(pool, group_id).await?;
    if group.user_id != user_id {
        tracing::warn!(
            "User {} attempted to use split group {} owned by {}",
            user_id,
            group_id,
            group.user_id
        );
        return Err(ApiError::Forbidden(
            "Split group does not belong to user".to_string(),
        ));
    }

    let members = repositories::split_group::list_members(pool, group_id).await?;
    Ok(members.into_iter().map(|m| m.person_id).collect())
}

/// Equal shares for the `member_count` other people in a split group.
///
/// The split is by `member_count + 1`, because the owner is an implicit member of
/// every group and pays their own share too. A group whose Splitwise counterpart has
/// five members holds four member rows here, and this returns four shares of a fifth
/// each; the owner's fifth is the remainder MOC derives at push time
/// (`|transaction.amount| - sum(splits)`) and never stores.
///
/// **Rounding: the person who logs the transaction pays the LEAST.** Members take the
/// ceiling of the per-head share and the payer takes what is left, so on any total
/// that does not divide evenly the payer's share is the smallest. Members stay exactly
/// equal to each other; the spare pennies are NOT handed out one at a time, because
/// unequal shares among the others are harder to explain than a slightly lighter payer.
///
/// Relationship to the frontend's "Split equally" button (`equalSplits`): they agree in
/// DIRECTION and differ in MECHANISM. Both leave the payer no worse off than anyone
/// else. But `equalSplits` hands the spare pennies out one at a time, so the others end
/// up a penny apart, whereas this gives every member the ceiling so they stay exactly
/// equal. That mechanism difference is why `equalGroupShares` exists in the frontend:
/// a group picker has to seed the division the server would derive, because the seeded
/// amounts are submitted verbatim and stored as-is.
///
/// (A previous version of this header claimed the rule was "the opposite of" the
/// frontend. It was describing the retired policy, and it was wrong about the
/// relationship as well as the rule.)
///
/// ⛔ DO NOT "FIX" THE EQUAL-MEMBER RULE INTO ONE-CENT-AT-A-TIME DISTRIBUTION.
/// Keeping the other members exactly equal is a deliberate constraint: it is easier to
/// explain both to the owner and to the people actually paying. The bounded exception
/// below is the price of that constraint, not a defect.
///
/// The exception, measured over the whole input domain rather than inferred: when the
/// total is tiny relative to the group, the ceiling share would add up to more than
/// the whole bill. A bare `ceil` overdraws there, so the ceiling is used only when it
/// fits and the floor is used otherwise. In that band the payer pays MORE than a
/// member by `total_cents % ways` — up to 7 cents at eight members, not "a penny or
/// two" as this comment previously said. You cannot give four people a cent each out of
/// one cent and keep them equal.
///
/// Why the guard is not optional: the bare `ceil(total/ways)` form has 84 cases with a
/// NEGATIVE payer share over totals 0.00 to 4.00 at 1 to 8 members. Worst is 1 cent
/// across 8 members, which charges them 8 cents against a 1 cent bill and leaves the
/// payer at minus 7 cents.
///
/// Measured edge of the band, above which the payer is never heavier:
///
/// | members | payer can exceed a member only up to |
/// |---------|--------------------------------------|
/// |       2 | 0.01                                 |
/// |       4 | 0.11                                 |
/// |       6 | 0.29                                 |
/// |       8 | 0.55                                 |
///
/// Pinned by `test_equal_member_shares_properties_hold_across_a_sweep`, which asserts
/// the strict property above 1.00 and the bound below it rather than skipping the
/// band, and by a mutation check: reverting this to the floor turns four tests red.
///
/// `total` is treated as a magnitude: the sign is applied by the caller according to
/// transaction direction.
///
/// ⛔ PRODUCTION DOES NOT CALL THIS. IT IS THE ORACLE, AND THAT IS DELIBERATE.
///
/// After the 2026-12-12 ruling the frontend calculates every share, so both derivation arms
/// were deleted and this function has **zero call sites in `src/`**. It is kept because it is
/// the independent implementation that `shared/test-vectors/split-shares.json` pins the
/// TypeScript rule against. Delete it and the frontend's money arithmetic is checked only by
/// its own fixture -- and a fixture asserts what its author believed, which is how a negative
/// payer share got recorded as an expected value once already.
///
/// ⇒ No comment-guard is needed to keep it alive: **14 call sites in `backend/tests/` make
/// its removal a compile error**, not a silent deletion. This note is the explanation; the
/// build is the protection.
pub fn equal_member_shares(total: &BigDecimal, member_count: usize) -> Vec<BigDecimal> {
    if member_count == 0 {
        return Vec::new();
    }

    let members = member_count as i64;
    let ways = members + 1;
    let hundred = BigDecimal::from(100);

    // Work in integer cents so the division is exact and the remainder is explicit.
    // `with_scale(0)` truncates toward zero.
    //
    // ⛔ THE JUSTIFICATION THAT USED TO BE HERE IS NO LONGER TRUE. It said the create path
    // accepts `amount` as a bare `f64` with no decimal-place validation, so a sub-cent tail
    // had to fall somewhere. Both halves of that are now false: the DTO is `BigDecimal`
    // behind `deserialize_money`, and `validate_splits_sum` refuses anything finer than a
    // cent -- on the create path AND the update path, with or without splits.
    //
    // ⇒ The truncation stays because this function takes a `BigDecimal` and is callable at
    // any scale, so it must do something defined with one. Sub-cent input can no longer
    // arrive through the API; if it ever does again, the tail falls to the payer rather than
    // being invented into a member's share.
    let total_cents = (total.abs() * &hundred).with_scale(0);
    // An amount too large for i64 cents is absurd but representable in DECIMAL(19,2),
    // and `unwrap_or(0)` turned it into every-member-owes-nothing: a silent wrong answer
    // where an error belongs.
    //
    // ⛔ SATURATING IS NOT A FIX AND THIS COMMENT USED TO IMPLY IT WAS. It said
    // "saturating keeps the shares monotonic in the amount", which is true and is not the
    // invariant that matters: above i64::MAX cents (~9.2e14 currency units) the shares are
    // derived from i64::MAX rather than from the real total, so **they no longer sum to the
    // total** -- the one property every other line of this function maintains. Monotonic
    // and correct are different claims.
    //
    // It is left saturating rather than returning an error because this function is
    // infallible by signature; making
    // it fallible for an input that cannot arise in a personal ledger would be a worse
    // trade. The real fix, if such an amount ever becomes reachable, is an upper bound in
    // `CreateTransactionRequest`/`UpdateTransactionRequest` validation, where a rejection
    // belongs -- not here, where the only options are a wrong number or a panic.
    let total_cents: i64 = total_cents.to_string().parse().unwrap_or(i64::MAX);

    // Members take the ceiling so the payer keeps the smallest share...
    let ceil_each = total_cents / ways + i64::from(total_cents % ways > 0);
    // ...unless that would charge the members more than the whole bill, which happens
    // for tiny totals and would otherwise drive the payer's share negative.
    let each_cents = if members * ceil_each <= total_cents {
        ceil_each
    } else {
        total_cents / ways
    };

    (0..member_count)
        .map(|_| BigDecimal::from(each_cents) / &hundred)
        .collect()
}

/// Create a new transaction with optional splits
pub async fn create_transaction(
    pool: &DbPool,
    user_id: Uuid,
    request: CreateTransactionRequest,
) -> Result<TransactionResponse, ApiError> {
    create_transaction_idempotent(pool, user_id, request, None)
        .await
        .map(|created| created.transaction)
}

/// Longest `Idempotency-Key` accepted; the column is `VARCHAR(255)`.
const MAX_IDEMPOTENCY_KEY_LEN: usize = 255;

/// Internal marker: the create lost the race for its idempotency key and rolled back.
const IDEMPOTENCY_KEY_TAKEN: &str = "idempotency key already used";

/// Result of [`create_transaction_idempotent`].
#[derive(Debug)]
pub struct CreatedTransaction {
    pub transaction: TransactionResponse,
    /// `true` when nothing was written: an earlier request with the same key already
    /// created `transaction`, so the caller must not push it to a provider again.
    pub replayed: bool,
}

fn validate_idempotency_key(key: &str) -> Result<(), ApiError> {
    let valid = !key.is_empty()
        && key.len() <= MAX_IDEMPOTENCY_KEY_LEN
        && key.bytes().all(|b| b.is_ascii_graphic());
    if valid {
        Ok(())
    } else {
        Err(ApiError::BadRequest(format!(
            "Idempotency-Key must be 1 to {MAX_IDEMPOTENCY_KEY_LEN} visible ASCII characters"
        )))
    }
}

async fn replay_idempotent_create(
    pool: &DbPool,
    user_id: Uuid,
    transaction_id: Uuid,
) -> Result<CreatedTransaction, ApiError> {
    tracing::info!(
        "Idempotent replay: returning transaction {} for user {} instead of creating another",
        transaction_id,
        user_id
    );
    Ok(CreatedTransaction {
        transaction: get_transaction(pool, transaction_id, user_id).await?,
        replayed: true,
    })
}

/// Create a transaction, at most once per `idempotency_key` (#124).
///
/// A client whose request timed out cannot know whether the create committed. When it
/// resends with the same key, this returns the transaction the first request created
/// (`replayed: true`) instead of writing a duplicate. The key is claimed inside the
/// same DB transaction as the row, so a retry that arrives while the first request is
/// still running waits for it and then replays it.
pub async fn create_transaction_idempotent(
    pool: &DbPool,
    user_id: Uuid,
    request: CreateTransactionRequest,
    idempotency_key: Option<String>,
) -> Result<CreatedTransaction, ApiError> {
    if let Some(key) = &idempotency_key {
        validate_idempotency_key(key)?;
        if let Some(existing) =
            repositories::transaction::find_idempotent_transaction_id(pool, user_id, key.clone())
                .await?
        {
            return replay_idempotent_create(pool, user_id, existing).await;
        }
    }

    // Validate request
    request.validate().map_err(|e| {
        tracing::warn!("Transaction validation failed: {}", e);
        ApiError::Validation(e.to_string())
    })?;

    // ⛔ Already a `BigDecimal`. This used to be `from_str(&request.amount.to_string())`,
    // left over from when the DTO held an `f64` -- a round-trip through a string that cannot
    // fail, with an error arm that could never be reached.
    let amount = request.amount.clone();

    // Verify account ownership
    let account = repositories::account::find_by_id(pool, request.account_id).await?;
    if account.user_id != user_id {
        tracing::warn!(
            "User {} attempted to create transaction for account {} owned by {}",
            user_id,
            request.account_id,
            account.user_id
        );
        return Err(ApiError::Unauthorized(
            "Account does not belong to user".to_string(),
        ));
    }

    // If category provided, verify it belongs to user
    if let Some(category_id) = request.category_id {
        let category = repositories::category::find_by_id(pool, category_id).await?;
        if category.user_id != user_id {
            tracing::warn!(
                "User {} attempted to use category {} owned by {}",
                user_id,
                category_id,
                category.user_id
            );
            return Err(ApiError::Unauthorized(
                "Category does not belong to user".to_string(),
            ));
        }
    }

    // If a split group was given, verify it belongs to the user and read its
    // membership now: a bad group id must fail before anything is written.
    let group_member_ids = match request.split_group_id {
        Some(group_id) => Some(resolve_group_members(pool, user_id, group_id).await?),
        None => None,
    };

    // Determine if this is an income transaction (for split sign logic later)
    let is_income = amount > BigDecimal::from(0);

    // ---- VALIDATE EVERYTHING BEFORE THE FIRST WRITE, THEN WRITE ATOMICALLY ------
    //
    // The transaction row used to be inserted here, with the duplicate-person and
    // non-member checks returning `Err` AFTER it. Each repository call takes its own
    // pooled connection and autocommits, so a 422 left a committed GHOST TRANSACTION:
    // visible in the list, and since account balances are computed from transactions
    // rather than stored, the balance was wrong by the transaction's amount with no
    // splits to explain it.
    //
    // The update path was rewritten to remove exactly this defect and this path was
    // given the new validations without the atomicity. Two defences now, deliberately:
    // every check that can run before a write does, AND the writes are wrapped so a
    // later `Err` rolls back regardless of ordering.

    // Work out the split rows to write, as (person, absolute share) pairs.
    //
    // Explicit `splits` always win, which is what keeps a group split EDITABLE: the
    // group decides who is in and seeds the amounts, it does not override what the
    // caller asked for.
    //
    // ⛔ AND WHEN `splits` IS OMITTED, NOTHING IS DERIVED -- on this path or on update.
    // This comment used to end "Only when `splits` is omitted does the group derive them",
    // which stayed true-looking for hours after the arm it described was deleted. The group
    // records WHICH group was used; it is not an instruction to compute.
    let split_pairs: Option<Vec<(Uuid, BigDecimal)>> = match (request.splits, &group_member_ids) {
        (Some(split_inputs), _) => {
            // The update path rejects duplicates; create did not, so a POST could store
            // two rows for the same person. That state is then invisible to the update
            // path forever, because its upsert map is keyed by `person_id` and
            // `transaction_splits` has no UNIQUE(transaction_id, person_id).
            let mut seen_persons = HashSet::new();
            for input in &split_inputs {
                if !seen_persons.insert(input.person_id) {
                    return Err(ApiError::Validation(
                        "Duplicate person_id in splits".to_string(),
                    ));
                }
            }

            let mut pairs = Vec::with_capacity(split_inputs.len());
            for split_input in split_inputs {
                // Already a `BigDecimal`; see the note on the amount above.
                let split_amount = split_input.amount;
                pairs.push((split_input.person_id, split_amount));
            }
            Some(pairs)
        }
        // ⛔ THE DERIVATION ARM IS DELETED. The owner ruled on 2026-12-12 that the
        // FRONTEND calculates splits and the backend takes numbers and validates them.
        //
        // There was a `(None, Some(member_ids))` arm here that derived equal shares from
        // the group's membership. It is gone, and so are two money bugs that lived in the
        // machinery for deciding WHETHER to derive:
        //
        //   - a dirty-map signal that read `[]` as "edited", so picking a group sent
        //     `splits: []` and the transaction billed nobody;
        //   - the same signal reading "Adjust shares" as an edit, so a later amount change
        //     resubmitted stale shares and the payer absorbed the difference.
        //
        // Neither was fixed. Both ceased to exist, because there is no longer a question
        // to answer: the client always sends `splits`.
        //
        // `split_group_id` is still stored. It records WHICH GROUP this was, which is what
        // the picker and the provider mapping need. It is no longer an instruction to
        // compute anything.
        (None, _) => None,
    };

    // Every person named must belong to the caller. Checked up front so a foreign
    // person id cannot leave a committed transaction behind.
    if let Some(pairs) = &split_pairs {
        for (person_id, _) in pairs {
            let person = repositories::person::find_by_id(pool, *person_id).await?;
            if person.user_id != user_id {
                tracing::warn!(
                    "User {} attempted to split with person {} owned by {}",
                    user_id,
                    person_id,
                    person.user_id
                );
                return Err(ApiError::Unauthorized(
                    "Person does not belong to user".to_string(),
                ));
            }
        }
    }

    // A split for someone outside the chosen group makes the group label a lie. Create
    // had no such check, so it could STORE a state every later update then refused
    // with a 422. There is no history on a create, so nothing is grandfathered.
    if let (Some(member_ids), Some(pairs)) = (&group_member_ids, &split_pairs) {
        let member_set: HashSet<Uuid> = member_ids.iter().copied().collect();
        let mut strangers = Vec::new();
        for (person_id, _) in pairs {
            if !member_set.contains(person_id) {
                let name = repositories::person::find_by_id(pool, *person_id)
                    .await
                    .map(|person| person.name)
                    .unwrap_or_else(|_| {
                        // ⛔ NEVER PUT THE UUID IN THE MESSAGE. The owner cannot act on
                        // "a1b2c3d4-...", and it is the kind of detail that ends up pasted
                        // into a screenshot. The id goes to the log, where it is useful.
                        tracing::warn!(
                            "split names person {person_id}, whose record could not be read"
                        );
                        "someone no longer in your people list".to_string()
                    });
                strangers.push(name);
            }
        }
        if !strangers.is_empty() {
            return Err(ApiError::Validation(format!(
                "These people are not members of the split group: {}. Add them to the \
                 group, or omit the group, before splitting with them.",
                strangers.join(", ")
            )));
        }
    }

    let new_transaction = NewTransaction {
        user_id,
        account_id: request.account_id,
        category_id: request.category_id,
        title: request.title.clone(),
        amount: amount.clone(),
        date: request.date,
        notes: request.notes.clone(),
        split_group_id: request.split_group_id,
    };

    let skip_split_sync = request.skip_split_sync;
    let claim_key = idempotency_key.clone();

    let written = repositories::in_transaction(
        pool,
        "create_transaction",
        move |conn| -> Result<
            (
                crate::models::Transaction,
                Option<Vec<crate::models::TransactionSplit>>,
            ),
            ApiError,
        > {
            let transaction =
                repositories::transaction::create_transaction_conn(conn, new_transaction)?;

            // Claim the key before anything else is written. Losing it means a request
            // with the same key committed first: roll this one back and replay that.
            if let Some(key) = &claim_key
                && !repositories::transaction::claim_idempotency_key_conn(
                    conn,
                    user_id,
                    key,
                    transaction.id,
                )?
            {
                return Err(ApiError::Conflict(IDEMPOTENCY_KEY_TAKEN.to_string()));
            }

            let splits = match split_pairs {
                Some(pairs) => {
                    let mut created = Vec::with_capacity(pairs.len());
                    for (person_id, split_amount) in pairs {
                        // Sign the split amount based on transaction direction:
                        // - Expense (amount < 0): positive split, they owe you
                        // - Income (amount > 0): negative split, you owe them
                        let signed_split_amount = if is_income {
                            -split_amount.abs()
                        } else {
                            split_amount.abs()
                        };

                        created.push(repositories::transaction::create_split_conn(
                            conn,
                            NewTransactionSplit {
                                transaction_id: transaction.id,
                                person_id,
                                amount: signed_split_amount,
                                sync_skipped: skip_split_sync,
                            },
                        )?);
                    }
                    Some(created)
                }
                None => None,
            };

            Ok((transaction, splits))
        },
    )
    .await;

    let (transaction, splits) = match written {
        Ok(written) => written,
        Err(ApiError::Conflict(marker)) if marker == IDEMPOTENCY_KEY_TAKEN => {
            // Lost the race to a concurrent request with the same key, which has
            // committed (the claim waited for it). Answer with what it created.
            let existing = match idempotency_key {
                Some(key) => {
                    repositories::transaction::find_idempotent_transaction_id(pool, user_id, key)
                        .await?
                }
                None => None,
            };
            return match existing {
                Some(id) => replay_idempotent_create(pool, user_id, id).await,
                None => Err(ApiError::Conflict(
                    "This request is already being processed. Check your transactions \
                     before trying again."
                        .to_string(),
                )),
            };
        }
        Err(e) => return Err(e),
    };

    tracing::info!(
        "Created transaction {} for user {}",
        transaction.id,
        user_id
    );

    // Build response
    let mut response = TransactionResponse::from(transaction);
    response.splits = splits.map(|s| s.into_iter().map(|split| split.into()).collect());

    Ok(CreatedTransaction {
        transaction: response,
        replayed: false,
    })
}

/// Get a transaction by ID with splits, debt metadata, and transfer info.
pub async fn get_transaction(
    pool: &DbPool,
    transaction_id: Uuid,
    user_id: Uuid,
) -> Result<TransactionResponse, ApiError> {
    // Fetch transaction with debt metadata via LEFT JOIN.
    // Detail view intentionally includes soft-deleted rows so it can render the
    // "deleted" banner rather than 404.
    let result =
        repositories::transaction::find_by_id_including_deleted(pool, transaction_id).await?;

    // Verify ownership
    if result.transaction.user_id != user_id {
        tracing::warn!(
            "User {} attempted to access transaction {} owned by {}",
            user_id,
            transaction_id,
            result.transaction.user_id
        );
        return Err(ApiError::Forbidden("Access denied".to_string()));
    }

    // Fetch splits
    let splits = repositories::transaction::list_splits_for_transaction(pool, transaction_id)
        .await?
        .into_iter()
        .map(|split| split.into())
        .collect::<Vec<_>>();

    // Convert with debt_metadata populated from LEFT JOIN via From impl
    let mut response = TransactionResponse::from(result);
    response.splits = if splits.is_empty() {
        None
    } else {
        Some(splits)
    };

    // Compute permanent_delete_at for soft-deleted transactions
    if let Some(deleted_at) = response.deleted_at {
        let retention_days = get_retention_days();
        response.permanent_delete_at =
            Some(compute_permanent_delete_at(deleted_at, retention_days));
    }

    // Fetch transfer info if this transaction is part of a transfer
    let transfer_map =
        repositories::transfer::find_transfer_info_for_transactions(pool, &[transaction_id])
            .await?;
    if let Some(info) = transfer_map.into_values().next() {
        response.transfer_info = Some(info);
    }

    Ok(response)
}

/// List transactions with filters
pub async fn list_transactions(
    pool: &DbPool,
    user_id: Uuid,
    filters: TransactionFilter,
) -> Result<Vec<TransactionResponse>, ApiError> {
    // Validate filters
    filters.validate().map_err(|e| {
        tracing::warn!("Transaction filter validation failed: {}", e);
        ApiError::Validation(e.to_string())
    })?;

    verify_filter_ownership(pool, user_id, &filters).await?;

    // Determine if we're listing soft-deleted transactions (for permanent_delete_at computation)
    let listing_deleted = filters.is_deleted == Some(true);

    // List transactions with debt metadata via LEFT JOIN
    // The is_deleted filter is passed through to the repository layer
    let results = repositories::transaction::list_transactions(pool, user_id, filters).await?;

    // Read retention days once if listing deleted transactions
    let retention_days = if listing_deleted {
        get_retention_days()
    } else {
        0
    };

    // Convert to responses with splits
    let mut responses = Vec::new();
    for result in results {
        let transaction_id = result.transaction.id;
        let mut response = TransactionResponse::from(result);

        // Compute permanent_delete_at for soft-deleted transactions
        if listing_deleted {
            if let Some(deleted_at) = response.deleted_at {
                response.permanent_delete_at =
                    Some(compute_permanent_delete_at(deleted_at, retention_days));
            }
        }

        // Fetch splits for this transaction
        let splits = repositories::transaction::list_splits_for_transaction(pool, transaction_id)
            .await?
            .into_iter()
            .map(|split| split.into())
            .collect::<Vec<_>>();

        response.splits = if splits.is_empty() {
            None
        } else {
            Some(splits)
        };

        responses.push(response);
    }

    // Batch-fetch transfer info for all transactions in the result set
    let transaction_ids: Vec<Uuid> = responses.iter().map(|r| r.id).collect();
    let transfer_map =
        repositories::transfer::find_transfer_info_for_transactions(pool, &transaction_ids).await?;

    // Populate transfer_info on each response that has a match
    for response in &mut responses {
        if let Some(info) = transfer_map.get(&response.id) {
            response.transfer_info = Some(info.clone());
        }
    }

    Ok(responses)
}

/// Count transactions matching `filters`, honouring the same ownership checks
/// as [`list_transactions`] but ignoring pagination. Used to report an honest
/// total (e.g. "showing 5 of 12") that is NOT subject to the list's page limit.
pub async fn count_transactions(
    pool: &DbPool,
    user_id: Uuid,
    filters: TransactionFilter,
) -> Result<i64, ApiError> {
    filters.validate().map_err(|e| {
        tracing::warn!("Transaction filter validation failed: {}", e);
        ApiError::Validation(e.to_string())
    })?;

    verify_filter_ownership(pool, user_id, &filters).await?;

    repositories::transaction::count_transactions(pool, user_id, filters).await
}

/// Every account/category id in a list filter must belong to the user. A
/// foreign or unknown id is a 404 (never 401, which would log the client out).
async fn verify_filter_ownership(
    pool: &DbPool,
    user_id: Uuid,
    filters: &TransactionFilter,
) -> Result<(), ApiError> {
    if let Some(account_ids) = &filters.account_id {
        for account_id in account_ids {
            match repositories::account::find_by_id(pool, *account_id).await {
                Ok(account) if account.user_id == user_id => {}
                Ok(_) | Err(ApiError::Database(diesel::result::Error::NotFound)) => {
                    return Err(ApiError::NotFound(format!(
                        "Account {} not found",
                        account_id
                    )));
                }
                Err(e) => return Err(e),
            }
        }
    }
    if let Some(cat) = &filters.category_id {
        for category_id in &cat.ids {
            match repositories::category::find_by_id(pool, *category_id).await {
                Ok(category) if category.user_id == user_id => {}
                Ok(_) | Err(ApiError::Database(diesel::result::Error::NotFound)) => {
                    return Err(ApiError::NotFound(format!(
                        "Category {} not found",
                        category_id
                    )));
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

/// The refusal for split rows naming people outside the transaction's group. When the
/// PUT is what points the transaction at the group (#120), the rows may be ones the owner
/// did not send, so the advice is about the group assignment, not about splitting.
fn stranger_message(names: &[String], group_changes: bool) -> String {
    if group_changes {
        format!(
            "These people are not members of the split group: {}. Add them to the group, \
             or remove their shares, before filing this transaction under it.",
            names.join(", ")
        )
    } else {
        format!(
            "These people are not members of the split group: {}. Add them to the group, \
             or clear the group, before splitting with them.",
            names.join(", ")
        )
    }
}

/// Update a transaction
pub async fn update_transaction(
    pool: &DbPool,
    transaction_id: Uuid,
    user_id: Uuid,
    request: UpdateTransactionRequest,
) -> Result<TransactionResponse, ApiError> {
    // Validate request
    request.validate().map_err(|e| {
        tracing::warn!("Transaction update validation failed: {}", e);
        ApiError::Validation(e.to_string())
    })?;

    // Fetch and verify ownership (must see already-deleted rows too)
    let result =
        repositories::transaction::find_by_id_including_deleted(pool, transaction_id).await?;
    if result.transaction.user_id != user_id {
        tracing::warn!(
            "User {} attempted to update transaction {} owned by {}",
            user_id,
            transaction_id,
            result.transaction.user_id
        );
        return Err(ApiError::Forbidden("Access denied".to_string()));
    }

    // If updating account, verify new account ownership
    if let Some(account_id) = request.account_id {
        let account = repositories::account::find_by_id(pool, account_id).await?;
        if account.user_id != user_id {
            return Err(ApiError::Unauthorized(
                "Account does not belong to user".to_string(),
            ));
        }
    }

    // If updating category, verify new category ownership
    if let Some(category_id) = request.category_id {
        let category = repositories::category::find_by_id(pool, category_id).await?;
        if category.user_id != user_id {
            return Err(ApiError::Unauthorized(
                "Category does not belong to user".to_string(),
            ));
        }
    }

    // ---- Split group resolution -------------------------------------------
    //
    // `request.split_group_id` is a double-Option: None = leave alone,
    // Some(None) = clear, Some(Some(id)) = set. Work out what the transaction will
    // end up with, and whether that is a change, BEFORE writing anything.
    let effective_group = match request.split_group_id {
        Some(incoming) => incoming,
        None => result.transaction.split_group_id,
    };

    // Verify ownership and read membership for whatever group we end up with. A bad
    // or foreign group id must fail before the update, not after.
    let effective_members = match effective_group {
        Some(group_id) => Some(resolve_group_members(pool, user_id, group_id).await?),
        None => None,
    };

    let existing_split_rows =
        repositories::transaction::list_splits_for_transaction(pool, transaction_id).await?;

    // A split for someone outside the group would make the group label describe a
    // split it does not match. Refuse, naming the people, rather than storing it.
    //
    // People who ALREADY have a split row on this transaction are grandfathered. Group
    // membership is edited independently of history, and removing someone from a group
    // deliberately leaves past transactions alone, so their rows legitimately outlive
    // their membership. Without this exemption, removing one member made every past
    // transaction that used the group permanently un-editable: the UI resends the
    // preserved rows on every edit, so changing just the title returned 422 and named
    // a person the owner had not mentioned. That is two of this feature's own rules
    // colliding, and the newly-added person is the only one worth policing.
    //
    // ⛔ BUT NOT WHEN THE GROUP ITSELF CHANGES (#120). Grandfathering exists for membership
    // that drifted AFTER the transaction was filed under its group. Newly pointing a
    // transaction at a group is the owner asserting that the split belongs to that group,
    // so every row it will end up with -- the request's, or the stored ones when the PUT
    // sends no `splits` -- must be a member. Exempting the stored rows here would exempt
    // exactly the rows being checked (the refusal could never fire), and gating the whole
    // check on `splits` being sent let `PUT {"split_group_id": A}` relabel a split for a
    // non-member with a 200. Re-sending the SAME group is not a change, so the title-only
    // edit the UI does after a membership change stays grandfathered.
    let group_changes =
        effective_group.is_some() && effective_group != result.transaction.split_group_id;
    if let Some(members) = &effective_members {
        let member_set: HashSet<Uuid> = members.iter().copied().collect();
        let grandfathered: HashSet<Uuid> = if group_changes {
            HashSet::new()
        } else {
            existing_split_rows
                .iter()
                .map(|row| row.person_id)
                .collect()
        };
        let effective_person_ids: Vec<Uuid> = match &request.splits {
            Some(split_inputs) => split_inputs.iter().map(|input| input.person_id).collect(),
            None if group_changes => existing_split_rows
                .iter()
                .map(|row| row.person_id)
                .collect(),
            None => Vec::new(),
        };
        let strangers: Vec<Uuid> = effective_person_ids
            .into_iter()
            .filter(|person_id| {
                !member_set.contains(person_id) && !grandfathered.contains(person_id)
            })
            .collect();
        if !strangers.is_empty() {
            let mut names = Vec::with_capacity(strangers.len());
            for person_id in &strangers {
                let name = repositories::person::find_by_id(pool, *person_id)
                    .await
                    .map(|p| p.name)
                    .unwrap_or_else(|_| {
                        // ⛔ NEVER PUT THE UUID IN THE MESSAGE. The owner cannot act on
                        // "a1b2c3d4-...", and it is the kind of detail that ends up pasted
                        // into a screenshot. The id goes to the log, where it is useful.
                        tracing::warn!(
                            "split names person {person_id}, whose record could not be read"
                        );
                        "someone no longer in your people list".to_string()
                    });
                names.push(name);
            }
            return Err(ApiError::Validation(stranger_message(
                &names,
                group_changes,
            )));
        }
    }

    // ⛔ THE SUM GUARD ON THE UPDATE PATH. IT WAS ABSENT HERE ENTIRELY.
    //
    // `validate_splits_sum` ran only inside `validate_transaction_request`, which is a
    // `#[validate(schema(..))]` on `CreateTransactionRequest` and on nothing else. So a PUT
    // could store splits totalling MORE than the transaction amount, and the payer's implied
    // share -- the remainder, never a stored row -- went NEGATIVE. Reachable through the edit
    // path for as long as the feature has existed.
    //
    // Found by `test_a_rejected_update_leaves_the_group_and_splits_untouched`, which was
    // written to check that a refusal rolls back and instead discovered there was no refusal.
    //
    // ⛔ AND IT CANNOT LIVE ON THE DTO. The obvious fix -- put the same
    // `#[validate(schema(..))]` on `UpdateTransactionRequest` -- half-closes it in a way that
    // reads as closed. `UpdateTransactionRequest.amount` is `Option<BigDecimal>`, so when a
    // PUT sends `splits` and no `amount` the sum must be compared against the amount ALREADY
    // STORED, which a DTO validator cannot see. It would check only the requests that happen
    // to carry an amount and wave through the commonest edit there is: shares changed, amount
    // untouched.
    //
    // ⇒ Hence the EFFECTIVE amount, here, where the stored row is in hand. And the SAME
    // function the create path calls, not a second comparison -- two copies of one rule is
    // how the validator and the store stopped agreeing in the first place. It covers the
    // 2dp scale check too, for both the splits and the amount.
    // ⛔ AND IT IS NOT GATED ON `splits` BEING SENT. THAT WAS THE OTHER HALF OF THE SAME BUG.
    //
    // This was wrapped in `if let Some(split_inputs) = &request.splits`, so it bounded the
    // direction a client SENDS and ignored the direction it OMITS. `PUT {"amount": -10.00}`
    // against a transaction holding 30.00 + 30.00 skipped the check entirely, stored the new
    // amount, left the rows alone, and left the payer's implied share at **-50.00** -- which
    // `split_sync_service` then pushes upstream as `owed_share: "-50.00"`.
    //
    // ⇒ The comment above once said "validation still bounds the damage". That was true only
    // of whatever was sent: a guard whose scope was narrower than its own description. The
    // name of its test, `..._with_no_amount_sent`, is the artefact showing only one direction
    // was ever considered.
    //
    // ⇒ So BOTH sides are effective now: the amount is the request's or the stored one, and
    // the splits are the request's or THE ROWS ALREADY STORED. Either field changing alone
    // re-checks the pair.
    let effective_amount = request
        .amount
        .as_ref()
        .unwrap_or(&result.transaction.amount);
    let effective_split_amounts: Vec<BigDecimal> = match &request.splits {
        Some(split_inputs) => split_inputs.iter().map(|i| i.amount.clone()).collect(),
        None => existing_split_rows
            .iter()
            .map(|row| row.amount.abs())
            .collect(),
    };
    crate::models::transaction_split::validate_splits_sum(
        &effective_split_amounts,
        effective_amount,
    )
    .map_err(|e| {
        ApiError::Validation(
            e.message
                .map(|m| m.to_string())
                .unwrap_or_else(|| "Invalid splits".to_string()),
        )
    })?;

    // Convert amount if provided
    // Already an `Option<BigDecimal>`; see the note in `create_transaction`.
    let amount = request.amount.clone();

    // ---- Everything that MUTATES happens inside ONE database transaction --------
    //
    // Previously the transaction row was written, then the split rows, and only then
    // were three validations reached, each of which could `return Err`. With a
    // connection per repository call there was nothing to roll back to, so a 422 left
    // the ledger half-edited: in one case 110.00 of splits against a 100.00 expense,
    // with the group label already changed. A refusal that corrupts state and then
    // reports failure is worse than either outcome on its own, because the caller is
    // told nothing happened.
    //
    // Cheap checks still run before this block (ownership, account and category, the
    // group's own validity) because a check that can be cheap should be. But the
    // guarantee no longer rests on remembering to order them that way: anything inside
    // this closure that returns `Err` rolls the whole edit back.
    let updates = crate::models::UpdateTransaction {
        account_id: request.account_id,
        category_id: request.category_id,
        title: request.title,
        amount,
        date: request.date,
        notes: request.notes,
        split_group_id: request.split_group_id,
    };

    let request_splits = request.splits;
    let members_for_closure = effective_members.clone();

    let (updated, splits) = repositories::in_transaction(
        pool,
        "update_transaction",
        move |conn| -> Result<
            (
                crate::models::Transaction,
                Option<Vec<crate::models::TransactionSplitResponse>>,
            ),
            ApiError,
        > {
            let updated =
                repositories::transaction::update_transaction_conn(conn, transaction_id, updates)?;

            // Re-read inside the transaction rather than trusting the earlier read.
            let existing_split_rows =
                repositories::transaction::list_splits_for_transaction_conn(conn, transaction_id)?;

            let split_pairs: Option<Vec<(Uuid, BigDecimal)>> = match request_splits {
                Some(split_inputs) => {
                    let mut seen_persons = HashSet::new();
                    for input in &split_inputs {
                        if !seen_persons.insert(input.person_id) {
                            return Err(ApiError::Validation(
                                "Duplicate person_id in splits".to_string(),
                            ));
                        }
                    }
                    let mut pairs = Vec::with_capacity(split_inputs.len());
                    for input in split_inputs {
                        let split_amount = input.amount;
                        pairs.push((input.person_id, split_amount));
                    }
                    Some(pairs)
                }
                // ⛔ THE UPDATE PATH NO LONGER DERIVES EITHER. Omitting `splits` means
                // "leave the split rows alone", full stop.
                //
                // Two arms used to live here and both called `equal_member_shares`: one
                // re-divided across the new members on a group change, one re-divided across
                // the current row holders on an amount change. The owner ruled on 2026-12-12
                // that the FRONTEND calculates and the backend takes numbers, and the create
                // path was changed to match -- leaving the backend dividing money on update
                // only. ⛔ That was WORSE than either consistent answer: the UI always sends
                // `splits`, so the arms were dead for the UI and live for direct API callers,
                // which is two behaviours chosen by who is calling.
                //
                // ⇒ CONSEQUENCE, CHOSEN RATHER THAN DISCOVERED: a PUT that changes the amount
                // without sending `splits` leaves the old member shares in place, so they stop
                // being an equal split and the payer absorbs the difference. Any client that
                // changes an amount on a split transaction must send the new splits. That is
                // the same bargain as "a client that computes an amount must round before
                // sending it" -- the arithmetic belongs to whoever knows the intent.
                //
                // Validation still bounds the damage: sum <= total and the 2dp scale check
                // apply to whatever is sent, and the payer's share stays the remainder.
                None => None,
            };

            // A split for someone outside the group would make the group label describe
            // a split it does not match. People who ALREADY have a row are
            // grandfathered: membership is edited independently of history, so their
            // rows legitimately outlive their membership, and refusing them made every
            // past transaction un-editable after a single membership change. Not when the
            // group itself changes, though (#120): see the pre-check above.
            if let Some(members) = &members_for_closure {
                let member_set: HashSet<Uuid> = members.iter().copied().collect();
                let grandfathered: HashSet<Uuid> = if group_changes {
                    HashSet::new()
                } else {
                    existing_split_rows
                        .iter()
                        .map(|row| row.person_id)
                        .collect()
                };
                let effective_person_ids: Vec<Uuid> = match &split_pairs {
                    Some(pairs) => pairs.iter().map(|(person_id, _)| *person_id).collect(),
                    None if group_changes => existing_split_rows
                        .iter()
                        .map(|row| row.person_id)
                        .collect(),
                    None => Vec::new(),
                };
                let mut strangers = Vec::new();
                for person_id in &effective_person_ids {
                    if !member_set.contains(person_id) && !grandfathered.contains(person_id) {
                        let name = repositories::person::find_by_id_conn(conn, *person_id)
                            .map(|person| person.name)
                            .unwrap_or_else(|_| {
                                // ⛔ NEVER PUT THE UUID IN THE MESSAGE. The owner cannot act on
                                // "a1b2c3d4-...", and it is the kind of detail that ends up pasted
                                // into a screenshot. The id goes to the log, where it is useful.
                                tracing::warn!(
                                    "split names person {person_id}, whose record could not be read"
                                );
                                "someone no longer in your people list".to_string()
                            });
                        strangers.push(name);
                    }
                }
                if !strangers.is_empty() {
                    return Err(ApiError::Validation(stranger_message(
                        &strangers,
                        group_changes,
                    )));
                }
            }

            let splits = if let Some(split_pairs) = split_pairs {
                let existing_map: HashMap<Uuid, crate::models::TransactionSplit> =
                    existing_split_rows
                        .iter()
                        .map(|s| (s.person_id, s.clone()))
                        .collect();
                // A transaction that was deliberately kept off the provider (created with
                // `skip_split_sync`, or a settlement) stays off it across edits: people
                // added later inherit the flag (#92).
                let inherit_sync_skipped = existing_split_rows.iter().any(|s| s.sync_skipped);
                let incoming_person_ids: HashSet<Uuid> = split_pairs
                    .iter()
                    .map(|(person_id, _)| *person_id)
                    .collect();

                let mut result_splits = Vec::new();
                for (person_id, split_amount) in split_pairs {
                    let person = repositories::person::find_by_id_conn(conn, person_id)?;
                    if person.user_id != user_id {
                        return Err(ApiError::Unauthorized(
                            "Person does not belong to user".to_string(),
                        ));
                    }

                    let signed_split_amount = if updated.amount > BigDecimal::from(0) {
                        -split_amount.abs()
                    } else {
                        split_amount.abs()
                    };

                    if let Some(existing) = existing_map.get(&person_id) {
                        result_splits.push(repositories::transaction::update_split_amount_conn(
                            conn,
                            existing.id,
                            signed_split_amount,
                        )?);
                    } else {
                        result_splits.push(repositories::transaction::create_split_conn(
                            conn,
                            NewTransactionSplit {
                                transaction_id,
                                person_id,
                                amount: signed_split_amount,
                                sync_skipped: inherit_sync_skipped,
                            },
                        )?);
                    }
                }

                // ---- Carry the remote expense forward across a membership change ----
                //
                // HARD RULE: a split row whose sync record points at a REMOTE EXPENSE is
                // never implicitly deleted. `split_sync_records.transaction_split_id` is
                // ON DELETE CASCADE, so dropping the last such row destroys the only
                // pointer to the expense: it keeps billing the old people upstream and
                // the re-push creates a SECOND one. Semantically it is the same expense;
                // only who shares it changed. So the pointer is re-anchored onto a
                // surviving row BEFORE the old rows go, and the re-push adjusts the
                // remote user list.
                let doomed: Vec<_> = existing_map
                    .iter()
                    .filter(|(person_id, _)| !incoming_person_ids.contains(person_id))
                    .map(|(_, split)| split.clone())
                    .collect();

                let mut outgoing: HashMap<Uuid, HashSet<String>> = HashMap::new();
                let mut template: HashMap<Uuid, crate::models::split_sync_record::SplitSyncRecord> =
                    HashMap::new();
                for split in &doomed {
                    for record in SplitSyncRecordRepository::find_by_split_id_conn(conn, split.id)?
                    {
                        if let Some(expense_id) = record.external_expense_id.clone() {
                            outgoing
                                .entry(record.split_provider_id)
                                .or_default()
                                .insert(expense_id);
                            template.insert(record.split_provider_id, record);
                        }
                    }
                }

                // Refuse only where carrying forward is genuinely ambiguous.
                for (provider_id, expense_ids) in &outgoing {
                    if expense_ids.len() > 1 {
                        let mut ids: Vec<&str> = expense_ids.iter().map(|id| id.as_str()).collect();
                        ids.sort_unstable();
                        return Err(ApiError::Validation(format!(
                            "This transaction's splits point at more than one expense on \
                             the same provider ({}), so the group cannot be changed without \
                             saying which expense should survive. Send `splits` explicitly, \
                             or unlink the extra expense first. (provider {})",
                            ids.join(", "),
                            provider_id
                        )));
                    }
                }

                for (provider_id, expense_ids) in outgoing {
                    // The held expense id, not merely "is it linked": a surviving row
                    // holding a DIFFERENT expense would otherwise look handled, and the
                    // departing row's expense would be orphaned silently.
                    let mut held: Option<String> = None;
                    for split in &result_splits {
                        if let Some(record) =
                            SplitSyncRecordRepository::find_by_split_and_provider_conn(
                                conn,
                                split.id,
                                provider_id,
                            )?
                        {
                            if let Some(expense_id) = record.external_expense_id {
                                held = Some(expense_id);
                                break;
                            }
                        }
                    }

                    let outgoing_id = expense_ids.into_iter().next();

                    if let Some(held_id) = held {
                        match &outgoing_id {
                            Some(outgoing) if outgoing == &held_id => continue,
                            Some(outgoing) => {
                                return Err(ApiError::Validation(format!(
                                    "This transaction's splits point at two different \
                                     expenses on the same provider ({} and {}), and this \
                                     edit would leave one of them with nothing linking it. \
                                     Send `splits` explicitly, or unlink one of the \
                                     expenses first.",
                                    held_id, outgoing
                                )));
                            }
                            None => continue,
                        }
                    }

                    // ⛔ THE ANCHOR MUST BELONG TO THIS PROVIDER. `result_splits.first()`
                    // ignored `provider_id`, so on a transaction whose rows span two
                    // providers a Splitwise expense could be re-anchored onto a row whose
                    // person maps to SplitPro only. That row is never in the Splitwise push
                    // bucket, so the expense would never be updated again and would keep
                    // billing the departed members: the orphaned-expense class this
                    // carry-forward exists to prevent, relocated rather than fixed (#117).
                    //
                    // Reachable without exotic state: the "spans more than one provider"
                    // refusal above only fires when the group is mapped, so an UNMAPPED
                    // group with multi-provider rows passes straight through to here.
                    let mut anchor = None;
                    for split in &result_splits {
                        if let Some(cfg) =
                            crate::repositories::person_split_config::find_by_person_id_conn(
                                conn,
                                split.person_id,
                            )?
                            && cfg.split_provider_id == provider_id
                        {
                            anchor = Some(split);
                            break;
                        }
                    }

                    // ⛔ NO SURVIVING ROWS AT ALL IS NOT THE AMBIGUOUS CASE. Emptying the
                    // splits of a synced transaction is a supported operation and the only
                    // way to un-split the 239 live transactions that carry an expense; the
                    // un-split path handles the remote side. There is simply nothing to
                    // anchor onto, which is what the original `first()` guard meant by
                    // `continue`. The first version of this fix refused here and
                    // `test_emptying_splits_on_a_synced_transaction_is_allowed` caught it.
                    if result_splits.is_empty() {
                        continue;
                    }

                    // No surviving row maps to this provider: nobody left on the
                    // transaction shares this expense, so it is RELEASED below and deleted
                    // on the provider once the edit commits, exactly like an un-split
                    // (#91). Carrying it onto a row of another provider would park it where
                    // no push ever reads it (#117), and refusing would make an ordinary
                    // "split with Nikil instead of Arpit" impossible whenever the two are
                    // mapped to different providers.
                    let Some(anchor) = anchor else {
                        tracing::info!(
                            "No remaining person on transaction {} maps to provider {}; its \
                             expense {:?} is released instead of carried forward",
                            transaction_id,
                            provider_id,
                            outgoing_id
                        );
                        continue;
                    };
                    let Some(source) = template.get(&provider_id) else {
                        continue;
                    };

                    tracing::info!(
                        "Carrying expense {:?} forward onto split {} so transaction {} keeps \
                         its remote expense across a membership change",
                        outgoing_id,
                        anchor.id,
                        transaction_id
                    );
                    // Upsert, not insert: the anchor may already hold a record for this
                    // provider whose `external_expense_id` is NULL (what a refused or
                    // failed push leaves), and `UNIQUE(split, provider)` would turn that
                    // into a 409 on an ordinary group change, rolling back the whole edit.
                    SplitSyncRecordRepository::upsert_for_split_and_provider_conn(
                        conn,
                        crate::models::split_sync_record::NewSplitSyncRecord {
                            transaction_split_id: anchor.id,
                            split_provider_id: provider_id,
                            external_expense_id: outgoing_id,
                            sync_status: source.sync_status.clone(),
                            last_sync_at: source.last_sync_at,
                            last_error: source.last_error.clone(),
                            retry_count: source.retry_count,
                        },
                    )
                    .and_then(|carried| {
                        // The group the expense sits in travels with it, so clearing the
                        // split group later still knows to move it out (#111).
                        SplitSyncRecordRepository::set_external_group_conn(
                            conn,
                            carried.id,
                            source.external_group_id.clone(),
                        )
                    })?;
                }

                // ---- Release any expense no surviving row holds any more (#109) ----
                //
                // Emptying the splits (or dropping everyone on one provider) means the
                // shared expense no longer exists in MOC, and PRINCIPLES.md principle 1
                // says it must not exist upstream either. But the provider call must not
                // fire from inside this transaction, which may still roll back. So one
                // record per released expense is DETACHED from its split row here and
                // anchored on the transaction instead: the split delete below then cannot
                // cascade away the only pointer to the expense. After the commit,
                // `SplitSyncService::release_expenses` deletes the expense and drops the
                // record, or marks it `failed` with the reason.
                let mut held_after: HashSet<(Uuid, String)> = HashSet::new();
                for split in &result_splits {
                    for record in SplitSyncRecordRepository::find_by_split_id_conn(conn, split.id)?
                    {
                        if let Some(expense_id) = record.external_expense_id {
                            held_after.insert((record.split_provider_id, expense_id));
                        }
                    }
                }
                let mut released: HashSet<(Uuid, String)> = HashSet::new();
                let mut release_ids = Vec::new();
                for split in &doomed {
                    for record in SplitSyncRecordRepository::find_by_split_id_conn(conn, split.id)?
                    {
                        // An expense already deleted upstream (the transaction is in the
                        // trash) has nothing left to release.
                        if record.status() == crate::models::split_sync_record::SyncStatus::Deleted
                        {
                            continue;
                        }
                        let Some(expense_id) = record.external_expense_id.clone() else {
                            continue;
                        };
                        let key = (record.split_provider_id, expense_id);
                        if held_after.contains(&key) || !released.insert(key) {
                            continue;
                        }
                        release_ids.push(record.id);
                    }
                }
                if !release_ids.is_empty() {
                    tracing::info!(
                        "Transaction {} releases {} remote expense(s); they are deleted on \
                         the provider once this edit commits",
                        transaction_id,
                        release_ids.len()
                    );
                    SplitSyncRecordRepository::release_ids_conn(
                        conn,
                        &release_ids,
                        transaction_id,
                    )?;
                }

                // Only now are the outgoing rows removed.
                for split in &doomed {
                    repositories::transaction::delete_split_by_id_conn(conn, split.id)?;
                }

                if result_splits.is_empty() {
                    None
                } else {
                    Some(
                        result_splits
                            .into_iter()
                            .map(|split| split.into())
                            .collect(),
                    )
                }
            } else if existing_split_rows.is_empty() {
                None
            } else {
                Some(
                    existing_split_rows
                        .into_iter()
                        .map(|split| split.into())
                        .collect(),
                )
            };

            Ok((updated, splits))
        },
    )
    .await?;

    tracing::info!(
        "Updated transaction {} for user {}",
        transaction_id,
        user_id
    );

    let mut response = TransactionResponse::from(updated);
    response.splits = splits;

    Ok(response)
}

/// Soft-delete a transaction (move to trash).
///
/// If the transaction is part of a transfer, both linked transactions are
/// soft-deleted atomically. Returns the soft-deleted transaction with
/// `deleted_at` and computed `permanent_delete_at`.
pub async fn delete_transaction(
    pool: &DbPool,
    transaction_id: Uuid,
    user_id: Uuid,
) -> Result<TransactionResponse, ApiError> {
    // Fetch and verify ownership (must see already-deleted rows too)
    let result =
        repositories::transaction::find_by_id_including_deleted(pool, transaction_id).await?;
    if result.transaction.user_id != user_id {
        tracing::warn!(
            "User {} attempted to delete transaction {} owned by {}",
            user_id,
            transaction_id,
            result.transaction.user_id
        );
        return Err(ApiError::Forbidden("Access denied".to_string()));
    }

    // Soft-delete inside one DB transaction, so the transfer lookup and the write
    // agree and a failure leaves nothing half-applied (#116).
    let transfer_id = repositories::in_transaction(pool, "delete_transaction", move |conn| {
        match repositories::transfer::find_transfer_by_transaction_id_conn(conn, transaction_id)? {
            // Soft-delete both transactions in the transfer
            Some(transfer) => {
                repositories::transfer::soft_delete_transfer_transactions_conn(conn, &transfer)?;
                Ok(Some(transfer.id))
            }
            // Soft-delete the standalone transaction
            None => {
                repositories::transaction::soft_delete_transaction_conn(conn, transaction_id)?;
                Ok(None)
            }
        }
    })
    .await?;

    match transfer_id {
        Some(transfer_id) => tracing::info!(
            "Soft-deleted transfer {} and both transactions for user {}",
            transfer_id,
            user_id
        ),
        None => tracing::info!(
            "Soft-deleted transaction {} for user {}",
            transaction_id,
            user_id
        ),
    }

    // Re-fetch the transaction to get the updated deleted_at timestamp
    // (row is now soft-deleted, so must include deleted rows)
    let updated_result =
        repositories::transaction::find_by_id_including_deleted(pool, transaction_id).await?;
    let mut response = TransactionResponse::from(updated_result);

    // Compute permanent_delete_at
    if let Some(deleted_at) = response.deleted_at {
        let retention_days = get_retention_days();
        response.permanent_delete_at =
            Some(compute_permanent_delete_at(deleted_at, retention_days));
    }

    Ok(response)
}

/// Restore a soft-deleted transaction from trash.
///
/// If the transaction is part of a transfer, both linked transactions are
/// restored. Returns the restored `TransactionResponse`.
pub async fn restore_transaction(
    pool: &DbPool,
    transaction_id: Uuid,
    user_id: Uuid,
) -> Result<TransactionResponse, ApiError> {
    // Fetch transaction — must include deleted rows for this deleted-record path
    let result =
        repositories::transaction::find_by_id_including_deleted(pool, transaction_id).await?;

    // Verify ownership
    if result.transaction.user_id != user_id {
        tracing::warn!(
            "User {} attempted to restore transaction {} owned by {}",
            user_id,
            transaction_id,
            result.transaction.user_id
        );
        return Err(ApiError::Forbidden("Access denied".to_string()));
    }

    // Verify the transaction is actually soft-deleted
    if !result.transaction.is_deleted {
        return Err(ApiError::BadRequest(
            "Transaction is not in trash".to_string(),
        ));
    }

    // Check if the transaction is part of a transfer. Both paths take back any
    // bank link a re-import took over, or refuse while that copy is live (#58).
    if let Some(transfer) =
        repositories::transfer::find_transfer_by_transaction_id(pool, transaction_id).await?
    {
        // Restore both transactions in the transfer
        repositories::bank_sync::restore_with_bank_links(
            pool,
            vec![transfer.from_transaction_id, transfer.to_transaction_id],
        )
        .await?;

        tracing::info!(
            "Restored transfer {} and both transactions for user {}",
            transfer.id,
            user_id
        );
    } else {
        // Restore the standalone transaction
        repositories::bank_sync::restore_with_bank_links(pool, vec![transaction_id]).await?;

        tracing::info!(
            "Restored transaction {} for user {}",
            transaction_id,
            user_id
        );
    }

    // Re-fetch the restored transaction to build the response
    let restored_result =
        repositories::transaction::find_by_id_including_deleted(pool, transaction_id).await?;

    // Fetch splits
    let splits = repositories::transaction::list_splits_for_transaction(pool, transaction_id)
        .await?
        .into_iter()
        .map(|split| split.into())
        .collect::<Vec<_>>();

    let mut response = TransactionResponse::from(restored_result);
    response.splits = if splits.is_empty() {
        None
    } else {
        Some(splits)
    };

    // Fetch transfer info
    let transfer_map =
        repositories::transfer::find_transfer_info_for_transactions(pool, &[transaction_id])
            .await?;
    if let Some(info) = transfer_map.into_values().next() {
        response.transfer_info = Some(info);
    }

    Ok(response)
}

/// Permanently delete a soft-deleted transaction.
///
/// The transaction must already be in the trash (`is_deleted == true`).
/// If the transaction is part of a transfer, both linked transactions,
/// the transfer record, associated splits, and debt metadata are all
/// hard-deleted.
pub async fn permanent_delete_transaction(
    pool: &DbPool,
    transaction_id: Uuid,
    user_id: Uuid,
) -> Result<(), ApiError> {
    // Fetch transaction — must include deleted rows for this deleted-record path
    let result =
        repositories::transaction::find_by_id_including_deleted(pool, transaction_id).await?;

    // Verify ownership
    if result.transaction.user_id != user_id {
        tracing::warn!(
            "User {} attempted to permanently delete transaction {} owned by {}",
            user_id,
            transaction_id,
            result.transaction.user_id
        );
        return Err(ApiError::Forbidden("Access denied".to_string()));
    }

    // Verify the transaction is actually soft-deleted
    if !result.transaction.is_deleted {
        return Err(ApiError::BadRequest(
            "Transaction is not in trash".to_string(),
        ));
    }

    // Every write below runs in ONE DB transaction (#116): a failure part-way used to
    // leave the splits (and with them their sync records) deleted under a transaction
    // that was still there.
    let transfer_id =
        repositories::in_transaction(pool, "permanent_delete_transaction", move |conn| {
            match repositories::transfer::find_transfer_by_transaction_id_conn(
                conn,
                transaction_id,
            )? {
                // Hard-delete both transactions and the transfer link (splits first; the
                // transfer row cascades)
                Some(transfer) => {
                    repositories::transfer::delete_transfer_and_transactions_conn(conn, &transfer)?;
                    Ok(Some(transfer.id))
                }
                None => {
                    // Delete splits first
                    repositories::transaction::delete_splits_for_transaction_conn(
                        conn,
                        transaction_id,
                    )?;
                    // Delete debt metadata if present
                    repositories::debt_transaction_metadata::delete_by_transaction_id_conn(
                        conn,
                        transaction_id,
                    )?;
                    // Hard-delete the transaction
                    repositories::transaction::hard_delete_transaction_conn(conn, transaction_id)?;
                    Ok(None)
                }
            }
        })
        .await?;

    match transfer_id {
        Some(transfer_id) => tracing::info!(
            "Permanently deleted transfer {} and both transactions for user {}",
            transfer_id,
            user_id
        ),
        None => tracing::info!(
            "Permanently deleted transaction {} for user {}",
            transaction_id,
            user_id
        ),
    }

    Ok(())
}

/// Bulk create transactions using a single multi-row INSERT.
///
/// This function validates all requests upfront, verifies account and category
/// ownership in batch, then inserts all transactions in a single SQL statement.
/// The insert is atomic — all succeed or none do.
///
/// **Note:** This function does NOT support splits. CSV imports typically don't
/// include splits. If splits are needed, use `create_transaction()` individually.
///
/// # Arguments
///
/// * `pool` - Database connection pool
/// * `user_id` - Authenticated user ID
/// * `account_id` - Target account ID (pre-verified by caller)
/// * `requests` - Vector of transaction creation requests
///
/// # Returns
///
/// Returns all created `TransactionResponse` objects on success.
///
/// # Errors
///
/// Returns `ApiError::Validation` if any request fails validation.
/// Returns `ApiError::Unauthorized` if any category doesn't belong to the user.
/// Returns `ApiError` from the database if the bulk insert fails.
pub async fn bulk_create_transactions(
    pool: &DbPool,
    user_id: Uuid,
    account_id: Uuid,
    requests: Vec<CreateTransactionRequest>,
    bank_sync_metadata: Option<BankSyncMetadata>,
) -> Result<BulkCreated, ApiError> {
    if requests.is_empty() {
        return Ok(BulkCreated {
            transactions: Vec::new(),
            already_imported: Vec::new(),
        });
    }

    // Validate bank sync metadata array length matches transactions
    if let Some(ref metadata) = bank_sync_metadata {
        if metadata.external_transaction_ids.len() != requests.len() {
            return Err(ApiError::Validation(format!(
                "bank_sync_metadata.external_transaction_ids length ({}) must match transactions length ({})",
                metadata.external_transaction_ids.len(),
                requests.len()
            )));
        }
    }

    // 1. Validate all requests upfront
    for (index, request) in requests.iter().enumerate() {
        request.validate().map_err(|e| {
            tracing::warn!(
                "Bulk create: validation failed for transaction at index {}: {}",
                index,
                e
            );
            ApiError::Validation(format!("Transaction at index {}: {}", index, e))
        })?;
    }

    // 2. Batch-verify category ownership: collect unique category IDs, verify each once
    let unique_category_ids: HashSet<Uuid> =
        requests.iter().filter_map(|r| r.category_id).collect();

    for category_id in &unique_category_ids {
        let category = repositories::category::find_by_id(pool, *category_id).await?;
        if category.user_id != user_id {
            tracing::warn!(
                "Bulk create: user {} attempted to use category {} owned by {}",
                user_id,
                category_id,
                category.user_id
            );
            return Err(ApiError::Unauthorized(
                "Category does not belong to user".to_string(),
            ));
        }
    }

    // 3. Build NewTransaction structs
    let new_transactions: Vec<NewTransaction> = requests
        .iter()
        .map(|request| {
            let amount = request.amount.clone();

            Ok(NewTransaction {
                user_id,
                account_id,
                category_id: request.category_id,
                title: request.title.clone(),
                amount,
                date: request.date,
                notes: request.notes.clone(),
                split_group_id: None,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    let count = new_transactions.len();

    // 4a. Bank imports: each transaction is created with its sync record in one
    // DB transaction that locks the connection, skipping rows already linked to a
    // live transaction (#141). Any failed write rolls the whole import back.
    if let Some(metadata) = bank_sync_metadata {
        let rows: Vec<repositories::bank_sync::LinkedImportRow> = new_transactions
            .into_iter()
            .zip(metadata.external_transaction_ids)
            .map(
                |(transaction, external_id)| repositories::bank_sync::LinkedImportRow {
                    external_id,
                    transaction,
                },
            )
            .collect();

        let outcomes = repositories::bank_sync::import_linked(
            pool,
            user_id,
            metadata.bank_provider_id,
            rows,
            repositories::bank_sync::RowFailure::AbortAll,
        )
        .await?
        .ok_or_else(|| ApiError::NotFound("Bank provider not found".to_string()))?;

        let mut created = Vec::new();
        let mut already_imported = Vec::new();
        for (index, outcome) in outcomes.into_iter().enumerate() {
            match outcome {
                repositories::bank_sync::LinkedImportOutcome::Created(t) => {
                    created.push(TransactionResponse::from(t))
                }
                repositories::bank_sync::LinkedImportOutcome::AlreadyImported => {
                    already_imported.push(index)
                }
                // AbortAll returns an error instead of a failed row.
                repositories::bank_sync::LinkedImportOutcome::Failed(e) => {
                    return Err(ApiError::InternalWithMessage(e));
                }
            }
        }

        tracing::info!(
            "Bulk created {} bank transactions for user {} in account {} ({} already imported)",
            created.len(),
            user_id,
            account_id,
            already_imported.len()
        );

        return Ok(BulkCreated {
            transactions: created,
            already_imported,
        });
    }

    // 4b. Single multi-row INSERT
    let transactions =
        repositories::transaction::bulk_create_transactions(pool, new_transactions).await?;

    tracing::info!(
        "Bulk created {} transactions for user {} in account {}",
        count,
        user_id,
        account_id
    );

    // 5. Convert to response DTOs
    let responses: Vec<TransactionResponse> = transactions
        .into_iter()
        .map(TransactionResponse::from)
        .collect();

    Ok(BulkCreated {
        transactions: responses,
        already_imported: Vec::new(),
    })
}

/// Result of [`bulk_create_transactions`].
#[derive(Debug)]
pub struct BulkCreated {
    /// The transactions that were created.
    pub transactions: Vec<TransactionResponse>,
    /// Request indexes skipped because that bank transaction is already imported.
    pub already_imported: Vec<usize>,
}

impl BulkCreated {
    /// One entry per skipped row, for the bulk-create response.
    pub fn skipped_errors(&self) -> Option<Vec<crate::models::bulk_transaction::BulkCreateError>> {
        if self.already_imported.is_empty() {
            return None;
        }
        Some(
            self.already_imported
                .iter()
                .map(|&index| crate::models::bulk_transaction::BulkCreateError {
                    index,
                    error: "Already imported, skipped.".to_string(),
                })
                .collect(),
        )
    }
}

/// Soft-delete up to [`BULK_DELETE_MAX`] transactions in one DB transaction.
/// Returns the response plus (transaction_id, split_id) pairs for split sync.
pub async fn bulk_delete_transactions(
    pool: &DbPool,
    user_id: Uuid,
    request: crate::models::transaction::BulkDeleteTransactionsRequest,
) -> Result<
    (
        crate::models::transaction::BulkDeleteTransactionsResponse,
        Vec<(Uuid, Uuid)>,
    ),
    ApiError,
> {
    use crate::models::transaction::{
        BULK_DELETE_MAX, BulkDeleteFailure, BulkDeleteTransactionsResponse,
    };

    if request.ids.is_empty() {
        return Err(ApiError::Validation("ids must not be empty".to_string()));
    }
    if request.ids.len() > BULK_DELETE_MAX {
        return Err(ApiError::Validation(format!(
            "At most {} ids can be deleted at once",
            BULK_DELETE_MAX
        )));
    }

    let outcome = repositories::transaction::bulk_soft_delete(pool, user_id, request.ids).await?;
    tracing::info!(
        "Bulk soft-deleted {} transactions for user {} ({} failed)",
        outcome.deleted_ids.len(),
        user_id,
        outcome.failed.len()
    );

    Ok((
        BulkDeleteTransactionsResponse {
            deleted: outcome.deleted_ids.len(),
            deleted_ids: outcome.deleted_ids,
            failed: outcome
                .failed
                .into_iter()
                .map(|(id, error)| BulkDeleteFailure { id, error })
                .collect(),
        },
        outcome.splits,
    ))
}
