use bigdecimal::BigDecimal;
use chrono::{DateTime, Duration, Utc};
use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use uuid::Uuid;
use validator::Validate;

use crate::repositories::split_sync_record::SplitSyncRecordRepository;
use crate::{
    DbPool,
    config::Config,
    errors::ApiError,
    models::{
        BankSyncMetadata, CreateTransactionRequest, NewBankSyncRecord, NewTransaction,
        NewTransactionSplit, TransactionFilter, TransactionResponse, UpdateTransactionRequest,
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

/// Equal shares for the `member_count` other people in a split group.
///
/// The split is by `member_count + 1`, because the owner is an implicit member of
/// every group and pays their own share too. A group whose Splitwise counterpart has
/// five members holds four member rows here, and this returns four shares of a fifth
/// each; the owner's fifth is the remainder MOC derives at push time
/// (`|transaction.amount| - sum(splits)`) and never stores.
///
/// Rounding: every member gets `floor(total_cents / n)` and **the owner absorbs the
/// remainder**, so the members are exactly equal to each other and the shares sum to
/// `total` to the cent. This is the opposite of the frontend's `equalSplits`
/// (`lib/ledger.ts`), which hands the spare cents to the others; that function serves
/// free-form splitting and is deliberately left alone.
///
/// `total` is treated as a magnitude: the sign is applied by the caller according to
/// transaction direction.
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
/// This matches the frontend's "Split equally" button, which already worked this way.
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
pub fn equal_member_shares(total: &BigDecimal, member_count: usize) -> Vec<BigDecimal> {
    if member_count == 0 {
        return Vec::new();
    }

    let members = member_count as i64;
    let ways = members + 1;
    let hundred = BigDecimal::from(100);

    // Work in integer cents so the division is exact and the remainder is explicit.
    // `with_scale(0)` truncates toward zero. Note the create path accepts `amount` as
    // a bare `f64` with no decimal-place validation, so a request can carry more than
    // two places even though the column is DECIMAL(19,2); truncating here means the
    // sub-cent tail falls to the payer rather than being invented into a member share.
    let total_cents = (total.abs() * &hundred).with_scale(0);
    let total_cents: i64 = total_cents.to_string().parse().unwrap_or(0);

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
    // Validate request
    request.validate().map_err(|e| {
        tracing::warn!("Transaction validation failed: {}", e);
        ApiError::Validation(e.to_string())
    })?;

    // Convert amount to BigDecimal
    let amount = BigDecimal::from_str(&request.amount.to_string()).map_err(|e| {
        tracing::error!("Failed to convert amount: {}", e);
        ApiError::Validation("Invalid amount".to_string())
    })?;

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

    // Create transaction
    // Determine if this is an income transaction (for split sign logic later)
    let is_income = amount > BigDecimal::from(0);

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

    let transaction =
        repositories::transaction::create_transaction(pool, user_id, new_transaction).await?;

    tracing::info!(
        "Created transaction {} for user {}",
        transaction.id,
        user_id
    );

    // Work out the split rows to write, as (person, absolute share) pairs.
    //
    // Explicit `splits` always win, which is what keeps a group split EDITABLE: the
    // group decides who is in and seeds the amounts, it does not override what the
    // caller asked for. Only when `splits` is omitted does the group derive them.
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
                let split_amount =
                    BigDecimal::from_str(&split_input.amount.to_string()).map_err(|e| {
                        tracing::error!("Failed to convert split amount: {}", e);
                        ApiError::Validation("Invalid split amount".to_string())
                    })?;
                pairs.push((split_input.person_id, split_amount));
            }
            Some(pairs)
        }
        (None, Some(member_ids)) => {
            // Equal shares by the group's size PLUS the owner. A zero-member group
            // yields no rows rather than an error: the label is still meaningful and
            // the owner may be about to add members.
            let shares = equal_member_shares(&amount, member_ids.len());
            Some(member_ids.iter().copied().zip(shares).collect())
        }
        (None, None) => None,
    };

    // The create path needs the same rule as the update path: a split for someone
    // outside the chosen group makes the group label a lie. Create had no such check,
    // so it could STORE a state that every later update then refused with a 422.
    // There is no history on a create, so nothing is grandfathered.
    if let (Some(member_ids), Some(pairs)) = (&group_member_ids, &split_pairs) {
        let member_set: HashSet<Uuid> = member_ids.iter().copied().collect();
        let mut strangers = Vec::new();
        for (person_id, _) in pairs {
            if !member_set.contains(person_id) {
                let name = repositories::person::find_by_id(pool, *person_id)
                    .await
                    .map(|person| person.name)
                    .unwrap_or_else(|_| person_id.to_string());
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

    let splits = if let Some(split_pairs) = split_pairs {
        let mut created_splits = Vec::new();
        for (person_id, split_amount) in split_pairs {
            // Verify person ownership
            let person = repositories::person::find_by_id(pool, person_id).await?;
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

            // Sign the split amount based on transaction direction:
            // - Expense (amount < 0): positive split → they owe you (you paid for them)
            // - Income (amount > 0): negative split → you owe them (you received money on their behalf)
            let signed_split_amount = if is_income {
                -split_amount.abs()
            } else {
                split_amount.abs()
            };

            let new_split = NewTransactionSplit {
                transaction_id: transaction.id,
                person_id,
                amount: signed_split_amount,
                sync_skipped: request.skip_split_sync,
            };

            let split =
                repositories::transaction::create_split(pool, transaction.id, new_split).await?;
            created_splits.push(split);
        }
        Some(created_splits)
    } else {
        None
    };

    // Build response
    let mut response = TransactionResponse::from(transaction);
    response.splits = splits.map(|s| s.into_iter().map(|split| split.into()).collect());

    Ok(response)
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
/// total (e.g. "showing 5 of 12") that is NOT subject to the list's 100-row cap.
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
    let group_changed =
        request.split_group_id.is_some() && effective_group != result.transaction.split_group_id;

    // Verify ownership and read membership for whatever group we end up with. A bad
    // or foreign group id must fail before the update, not after.
    let effective_members = match effective_group {
        Some(group_id) => Some(resolve_group_members(pool, user_id, group_id).await?),
        None => None,
    };

    let existing_split_rows =
        repositories::transaction::list_splits_for_transaction(pool, transaction_id).await?;

    // Assigning a group to a transaction that already has FREE-FORM splits, without
    // saying what the splits should become, is refused rather than resolved.
    //
    // Both plausible resolutions are wrong: silently re-deriving would overwrite
    // amounts the owner set by hand, and silently keeping the old rows could leave a
    // split for someone who is not in the group, making the group label a lie. So the
    // caller is told to be explicit. The UI always sends `splits` on edit, so this
    // only ever surfaces to a direct API caller.
    //
    // The `split_group_id.is_none()` condition is what scopes this to free-form
    // splits. Without it, switching from group A to group B would be refused too,
    // even though those rows were themselves derived FROM group A and re-deriving
    // them is exactly the right answer. There is no hand-set amount to protect when
    // the transaction already belonged to a group.
    if group_changed
        && effective_group.is_some()
        && request.splits.is_none()
        && !existing_split_rows.is_empty()
        && result.transaction.split_group_id.is_none()
    {
        return Err(ApiError::Validation(
            "Transaction already has splits. Send `splits` explicitly (or an empty \
             list) when assigning a split group, so existing shares are not \
             overwritten silently."
                .to_string(),
        ));
    }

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
    if let (Some(members), Some(split_inputs)) = (&effective_members, &request.splits) {
        let member_set: HashSet<Uuid> = members.iter().copied().collect();
        let grandfathered: HashSet<Uuid> = existing_split_rows
            .iter()
            .map(|row| row.person_id)
            .collect();
        let strangers: Vec<Uuid> = split_inputs
            .iter()
            .map(|input| input.person_id)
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
                    .unwrap_or_else(|_| person_id.to_string());
                names.push(name);
            }
            return Err(ApiError::Validation(format!(
                "These people are not members of the split group: {}. Add them to the \
                 group, or clear the group, before splitting with them.",
                names.join(", ")
            )));
        }
    }

    // Convert amount if provided
    let amount = if let Some(amt) = request.amount {
        Some(BigDecimal::from_str(&amt.to_string()).map_err(|e| {
            tracing::error!("Failed to convert amount: {}", e);
            ApiError::Validation("Invalid amount".to_string())
        })?)
    } else {
        None
    };

    // Create update struct
    //
    // `split_group_id` is passed through as the double-Option it arrived as, so the
    // repository can tell "leave alone" from "set to NULL". Forgetting this line is
    // the single most likely way group support ships broken: the field would be
    // parsed from JSON and thrown away, with no compile error and a 200 response.
    let updates = crate::models::UpdateTransaction {
        account_id: request.account_id,
        category_id: request.category_id,
        title: request.title,
        amount,
        date: request.date,
        notes: request.notes,
        split_group_id: request.split_group_id,
    };

    // Update transaction
    let updated =
        repositories::transaction::update_transaction(pool, transaction_id, updates).await?;

    tracing::info!(
        "Updated transaction {} for user {}",
        transaction_id,
        user_id
    );

    // Did the amount actually MOVE? `request.amount.is_some()` only says the caller
    // mentioned it, and a PUT restating the current amount must not re-derive.
    let amount_changed = updated.amount != result.transaction.amount;

    // Were the existing rows produced by derivation, or set by hand? Compare them to
    // what derivation would have produced for the OLD amount and the people actually
    // on the rows. If they match, re-deriving replaces like with like; if they do
    // not, the owner has tuned them and they must survive.
    let shares_were_derived = {
        let expected = equal_member_shares(&result.transaction.amount, existing_split_rows.len());
        existing_split_rows.len() == expected.len()
            && existing_split_rows
                .iter()
                .all(|row| expected.iter().any(|share| &row.amount.abs() == share))
    };

    // Work out the split rows to write, as (person, absolute share) pairs.
    //
    // Explicit `splits` win. Otherwise a group derives them, but ONLY when there is a
    // reason to: the group was just assigned, or the amount moved and the shares have
    // to be re-derived so they still sum exactly to the total.
    //
    // When the group is unchanged and the amount is unchanged, existing rows are left
    // strictly alone. That is what makes removing a member from a group leave already
    // synced transactions untouched: nothing re-derives them behind the owner's back.
    let split_pairs: Option<Vec<(Uuid, BigDecimal)>> = match request.splits {
        Some(split_inputs) => {
            // Validate no duplicate person_ids in the request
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
                let split_amount =
                    BigDecimal::from_str(&input.amount.to_string()).map_err(|e| {
                        tracing::error!("Failed to convert split amount: {}", e);
                        ApiError::Validation("Invalid split amount".to_string())
                    })?;
                pairs.push((input.person_id, split_amount));
            }
            Some(pairs)
        }
        None => match &effective_members {
            // Re-derive only when a DERIVATION INPUT actually changed, and only when
            // the rows we would overwrite were themselves derived.
            //
            // `group_changed || request.amount.is_some()` was too broad on both
            // counts. A PUT that merely restates the current amount is not a change,
            // and a PUT that changes the amount must not silently replace shares the
            // owner set by hand: they asked to change the amount, not the division.
            Some(members) if group_changed || amount_changed => {
                if group_changed || shares_were_derived {
                    let shares = equal_member_shares(&updated.amount, members.len());
                    Some(members.iter().copied().zip(shares).collect())
                } else {
                    // Hand-set shares on a group transaction survive an amount
                    // change. They will no longer sum to the new total, which is the
                    // owner's business and is already how free-form splits behave.
                    None
                }
            }
            _ => None,
        },
    };

    // Handle splits if provided (upsert strategy: preserves split IDs for sync records)
    let splits = if let Some(split_pairs) = split_pairs {
        // Build person_id → existing split lookup
        let existing_map: HashMap<Uuid, crate::models::transaction_split::TransactionSplit> =
            existing_split_rows
                .into_iter()
                .map(|s| (s.person_id, s))
                .collect();

        // Track which existing person_ids are still present in the incoming request
        let incoming_person_ids: HashSet<Uuid> = split_pairs
            .iter()
            .map(|(person_id, _)| *person_id)
            .collect();

        let mut result_splits = Vec::new();

        for (person_id, split_amount) in split_pairs {
            // Verify person ownership
            let person = repositories::person::find_by_id(pool, person_id).await?;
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

            // Sign the split amount based on transaction direction:
            // - Expense (amount < 0): positive split → they owe you (you paid for them)
            // - Income (amount > 0): negative split → you owe them (you received money on their behalf)
            let signed_split_amount = if updated.amount > BigDecimal::from(0) {
                -split_amount.abs()
            } else {
                split_amount.abs()
            };

            if let Some(existing) = existing_map.get(&person_id) {
                // UPDATE existing split amount (preserves split ID and sync records)
                let updated_split = repositories::transaction::update_split_amount(
                    pool,
                    existing.id,
                    signed_split_amount,
                )
                .await?;
                result_splits.push(updated_split);
            } else {
                // CREATE new split
                let new_split = NewTransactionSplit {
                    transaction_id,
                    person_id,
                    amount: signed_split_amount,
                    // Update path is out of scope for the skip-sync flag; keep
                    // the default (not skipped).
                    sync_skipped: false,
                };
                let split =
                    repositories::transaction::create_split(pool, transaction_id, new_split)
                        .await?;
                result_splits.push(split);
            }
        }

        // ---- Carry the remote expense forward across a membership change --------
        //
        // HARD RULE: a split row whose sync record points at a REMOTE EXPENSE is never
        // implicitly deleted. A record with no `external_expense_id` (pending, or
        // failed before it ever linked) carries no pointer worth preserving, so its row
        // is deleted and the record goes with it — the `filter_map` below is what draws
        // that line, and the rule is about pointers, not records.
        // `split_sync_records.transaction_split_id` is `ON DELETE CASCADE`, so dropping
        // such a row destroys the only pointer MOC has to the remote expense. If every
        // row carrying a pointer goes in one edit, the expense is orphaned upstream:
        // it keeps billing the old people, and the re-push finds no link and creates a
        // SECOND expense. That is the defect class the v1.0.5 collision fix exists to
        // prevent, and switching a transaction to a group sharing no members walks
        // straight into it.
        //
        // Semantically this is the SAME expense; only who shares it changed. So the
        // pointer is re-anchored onto a surviving row and the re-push adjusts the
        // remote user list via `update_expense`. One expense, no orphan.
        //
        // Ordering matters: the pointer is attached to its new row BEFORE the old rows
        // are deleted, so at no instant does the transaction have no pointer.
        let doomed: Vec<_> = existing_map
            .iter()
            .filter(|(person_id, _)| !incoming_person_ids.contains(person_id))
            .map(|(_, split)| split.clone())
            .collect();

        // What do the outgoing rows point at, per provider?
        let mut outgoing: HashMap<Uuid, HashSet<String>> = HashMap::new();
        let mut template: HashMap<Uuid, crate::models::split_sync_record::SplitSyncRecord> =
            HashMap::new();
        for split in &doomed {
            for record in SplitSyncRecordRepository::find_by_split_id(pool, split.id)? {
                if let Some(expense_id) = record.external_expense_id.clone() {
                    outgoing
                        .entry(record.split_provider_id)
                        .or_default()
                        .insert(expense_id);
                    template.insert(record.split_provider_id, record);
                }
            }
        }

        // Refuse ONLY where carrying forward is genuinely ambiguous: the outgoing rows
        // for one provider point at more than one distinct expense, so there is no
        // single answer to which expense this transaction still owns. Everything else
        // must just work, because switching a group is an ordinary thing to do.
        for (provider_id, expense_ids) in &outgoing {
            if expense_ids.len() > 1 {
                let mut ids: Vec<&str> = expense_ids.iter().map(|id| id.as_str()).collect();
                ids.sort_unstable();
                return Err(ApiError::Validation(format!(
                    "This transaction's splits point at more than one expense on the same \
                     provider ({}), so the group cannot be changed without saying which \
                     expense should survive. Send `splits` explicitly, or unlink the \
                     extra expense first. (provider {})",
                    ids.join(", "),
                    provider_id
                )));
            }
        }

        if !outgoing.is_empty() && result_splits.is_empty() {
            return Err(ApiError::Validation(
                "This transaction is linked to an expense on a split provider, so its \
                 splits cannot all be removed by this edit: there would be nothing left \
                 holding the link and the expense would be orphaned. Clear the split \
                 group first, or delete the transaction."
                    .to_string(),
            ));
        }

        // Attach each surviving pointer to a row that will still exist.
        for (provider_id, expense_ids) in outgoing {
            // What, if anything, do the SURVIVING rows already point at for this
            // provider? This has to be the expense id and not merely "yes or no".
            //
            // With a bare boolean, a surviving row holding expense X while a doomed row
            // holds a different expense Y looks like "already linked", the carry is
            // skipped, the doomed row is deleted, its record cascades, and **Y is
            // orphaned silently with a 200** — the same defect this block exists to
            // prevent, reached through a narrower door. The ambiguity check above
            // cannot catch it either, because it is built only from the doomed rows, so
            // it sees {Y} alone and finds nothing to disagree with.
            let mut held: Option<String> = None;
            for split in &result_splits {
                if let Some(record) = SplitSyncRecordRepository::find_by_split_and_provider(
                    pool,
                    split.id,
                    provider_id,
                )? {
                    if let Some(expense_id) = record.external_expense_id {
                        held = Some(expense_id);
                        break;
                    }
                }
            }

            let outgoing_id = expense_ids.into_iter().next();

            if let Some(held_id) = held {
                match &outgoing_id {
                    // The surviving row already holds the very expense we were going
                    // to carry. Nothing to do.
                    Some(outgoing) if outgoing == &held_id => continue,
                    // Two different expenses, one of which is about to lose its only
                    // anchor. There is no single answer to which one this transaction
                    // still owns, so refuse rather than silently dropping one.
                    Some(outgoing) => {
                        return Err(ApiError::Validation(format!(
                            "This transaction's splits point at two different expenses on \
                             the same provider ({} and {}), and this edit would leave one \
                             of them with nothing linking it. Send `splits` explicitly, or \
                             unlink one of the expenses first.",
                            held_id, outgoing
                        )));
                    }
                    None => continue,
                }
            }

            let Some(anchor) = result_splits.first() else {
                continue;
            };
            let Some(source) = template.get(&provider_id) else {
                continue;
            };
            let expense_id = outgoing_id;

            tracing::info!(
                "Carrying expense {:?} forward onto split {} so transaction {} keeps its \
                 remote expense across a membership change",
                expense_id,
                anchor.id,
                transaction_id
            );
            SplitSyncRecordRepository::create(
                pool,
                crate::models::split_sync_record::NewSplitSyncRecord {
                    transaction_split_id: anchor.id,
                    split_provider_id: provider_id,
                    external_expense_id: expense_id,
                    sync_status: source.sync_status.clone(),
                    last_sync_at: source.last_sync_at,
                    last_error: source.last_error.clone(),
                    retry_count: source.retry_count,
                },
            )?;
        }

        // Only now are the outgoing rows removed. Their pointers already live on a
        // surviving row, so the cascade cannot lose anything.
        for split in &doomed {
            repositories::transaction::delete_split_by_id(pool, split.id).await?;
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
    } else {
        // Nothing to write: report the rows exactly as they already are. Reuses the
        // list fetched before the update instead of re-querying, which is also the
        // proof that this branch touched nothing.
        if existing_split_rows.is_empty() {
            None
        } else {
            Some(
                existing_split_rows
                    .into_iter()
                    .map(|split| split.into())
                    .collect(),
            )
        }
    };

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

    // Check if the transaction is part of a transfer
    if let Some(transfer) =
        repositories::transfer::find_transfer_by_transaction_id(pool, transaction_id).await?
    {
        // Soft-delete both transactions in the transfer
        repositories::transfer::soft_delete_transfer_transactions(pool, &transfer).await?;

        tracing::info!(
            "Soft-deleted transfer {} and both transactions for user {}",
            transfer.id,
            user_id
        );
    } else {
        // Soft-delete the standalone transaction
        repositories::transaction::soft_delete_transaction(pool, transaction_id).await?;

        tracing::info!(
            "Soft-deleted transaction {} for user {}",
            transaction_id,
            user_id
        );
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

    // Check if the transaction is part of a transfer
    if let Some(transfer) =
        repositories::transfer::find_transfer_by_transaction_id(pool, transaction_id).await?
    {
        // Restore both transactions in the transfer
        repositories::transfer::restore_transfer_transactions(pool, &transfer).await?;

        tracing::info!(
            "Restored transfer {} and both transactions for user {}",
            transfer.id,
            user_id
        );
    } else {
        // Restore the standalone transaction
        repositories::transaction::restore_transaction(pool, transaction_id).await?;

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

    // Check if the transaction is part of a transfer
    if let Some(transfer) =
        repositories::transfer::find_transfer_by_transaction_id(pool, transaction_id).await?
    {
        // Hard-delete both transactions and the transfer link atomically
        // (delete_transfer_and_transactions handles splits deletion and cascade)
        repositories::transfer::delete_transfer_and_transactions(pool, &transfer).await?;

        tracing::info!(
            "Permanently deleted transfer {} and both transactions for user {}",
            transfer.id,
            user_id
        );
    } else {
        // Delete splits first
        repositories::transaction::delete_splits_for_transaction(pool, transaction_id).await?;

        // Delete debt metadata if present
        repositories::debt_transaction_metadata::delete_by_transaction_id(pool, transaction_id)
            .await?;

        // Hard-delete the transaction
        repositories::transaction::hard_delete_transaction(pool, transaction_id).await?;

        tracing::info!(
            "Permanently deleted transaction {} for user {}",
            transaction_id,
            user_id
        );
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
) -> Result<Vec<TransactionResponse>, ApiError> {
    if requests.is_empty() {
        return Ok(Vec::new());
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
            let amount = BigDecimal::from_str(&request.amount.to_string()).map_err(|e| {
                tracing::error!("Failed to convert amount: {}", e);
                ApiError::Validation("Invalid amount".to_string())
            })?;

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

    // 4. Single multi-row INSERT
    let transactions =
        repositories::transaction::bulk_create_transactions(pool, new_transactions).await?;

    tracing::info!(
        "Bulk created {} transactions for user {} in account {}",
        count,
        user_id,
        account_id
    );

    // 5. Create bank sync records if metadata is present
    if let Some(metadata) = bank_sync_metadata {
        let sync_records: Vec<NewBankSyncRecord> = transactions
            .iter()
            .zip(metadata.external_transaction_ids.iter())
            .map(|(txn, external_id)| NewBankSyncRecord {
                bank_provider_id: metadata.bank_provider_id,
                external_transaction_id: external_id.clone(),
                transaction_id: Some(txn.id),
            })
            .collect();

        let record_count = sync_records.len();
        repositories::bank_sync::create_records(pool, sync_records).await?;

        tracing::info!(
            "Created {} bank sync records for provider {}",
            record_count,
            metadata.bank_provider_id
        );
    }

    // 6. Convert to response DTOs
    let responses: Vec<TransactionResponse> = transactions
        .into_iter()
        .map(TransactionResponse::from)
        .collect();

    Ok(responses)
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
