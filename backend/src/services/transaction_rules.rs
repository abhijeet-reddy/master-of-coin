//! The split rules that BOTH transaction write paths apply (#112).
//!
//! `create_transaction` and `update_transaction` used to carry their own copy of every
//! split rule, and the copies drifted: PR #107 found four rules that update enforced
//! and create did not, one per review round. This module is the single home for the
//! rules that do not depend on which path is writing. A rule added here is one edit,
//! and both paths pick it up through [`check_split_rows`].
//!
//! The two paths still have different SHAPES, and that is a real constraint: create
//! validates and then writes, while update needs what the rows were and what they will
//! become, so part of its checking has to happen inside its database transaction. So
//! the path-specific parts stay in `transaction_service`. Each path states below which
//! shared rules it applies, and where.
//!
//! | Rule | Create | Update |
//! | --- | --- | --- |
//! | Group belongs to the caller ([`resolve_group_members`]) | `split_group_id` from the request | the group the transaction ends up with |
//! | No person twice ([`split_shares`]) | yes | yes |
//! | Every person belongs to the caller ([`check_split_rows`]) | yes, before the first write | yes, before the first split write; a non-member's owner is also checked in the pre-check, before they are named (#174) |
//! | Group members only ([`MembershipCheck`]) | every row, nothing exempt | grandfathers stored rows unless the group changes (#120); also pre-checked before the transaction |
//! | Share sign follows the transaction's direction ([`signed_share`]) | yes | yes, against the amount after the edit |
//! | Shares fit the amount, 2dp ([`check_split_sum`]) | yes (the DTO validator refuses first) | yes, against the effective amount and rows |
//! | A payment's shares are all of it, and more ([`check_payment`]) | yes, on the rows just written | yes, on the rows after the edit |
//!
//! Path-specific, deliberately NOT shared:
//!
//! - **Grandfathering** (update only): rows that outlived a membership change stay
//!   editable while the group is unchanged. A create has no history to grandfather.
//! - **Effective values** (update only): the sum and membership checks run over the
//!   request's values or, where the request omits them, the stored ones.
//! - **`sync_skipped` on new rows**: create takes `skip_split_sync` from the request;
//!   update inherits it from the stored rows (#92).
//! - **The carry-forward and release of remote expenses** (update only).
//! - **The provider push**: create pushes unless `skip_split_sync`; update always calls
//!   `sync_on_update`, which skips a `sync_skipped` transaction itself (#91/#92).
//!
//! Imports (#367) create transactions too, many at a time. They and
//! `create_transaction` share [`SplitPlan`], so the "Create" column is one piece of code.
//!
//! ⛔ Any change to either write path re-checks this table. A rule that applies to both
//! belongs in this module, not in a second copy.

use std::collections::HashSet;

use bigdecimal::{BigDecimal, Signed};
use diesel::PgConnection;
use uuid::Uuid;

use crate::{
    DbPool,
    errors::ApiError,
    models::{
        NewTransactionSplit, Person, Transaction, TransactionSplit,
        payment::{Payment, PaymentInfo},
        split_link::SplitLinkInput,
        transaction::TransactionSplitInput,
    },
    repositories,
    services::split_comparison::is_between_people,
    types::AccountType,
    utils::decimal::money_string,
};

/// One split row as the caller asked for it: the person and the unsigned share.
pub type SplitShare = (Uuid, BigDecimal);

/// Rule: a split group must belong to the caller. Returns its member person ids.
///
/// Ordered by `created_at` for stability. Note that `set_members` inserts every row in
/// one statement, so members routinely share a `created_at` and the order within a
/// group is not actually guaranteed. That is harmless while every derived share is
/// equal; it would matter the moment shares stop being equal (per-member weights).
pub async fn resolve_group_members(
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

/// Rule: a person appears at most once in `splits`. Returns the rows to write.
///
/// `transaction_splits` has no UNIQUE(transaction_id, person_id), and the update path's
/// upsert is keyed by `person_id`, so a second row for one person would be stored and
/// then be invisible to every later edit.
///
/// `None` (no `splits` sent) stays `None`: nothing is derived from a group on either
/// path. The owner ruled on 2026-12-12 that the frontend calculates shares and the
/// backend takes numbers and validates them.
pub fn split_shares(
    inputs: Option<Vec<TransactionSplitInput>>,
) -> Result<Option<Vec<SplitShare>>, ApiError> {
    let Some(inputs) = inputs else {
        return Ok(None);
    };
    let mut seen = HashSet::with_capacity(inputs.len());
    for input in &inputs {
        if !seen.insert(input.person_id) {
            return Err(ApiError::Validation(
                "Duplicate person_id in splits".to_string(),
            ));
        }
    }
    Ok(Some(
        inputs
            .into_iter()
            .map(|input| (input.person_id, input.amount))
            .collect(),
    ))
}

/// Rule: every person named in a split belongs to the caller.
pub fn ensure_person_belongs(person: &Person, user_id: Uuid) -> Result<(), ApiError> {
    if person.user_id == user_id {
        return Ok(());
    }
    tracing::warn!(
        "User {} attempted to split with person {} owned by {}",
        user_id,
        person.id,
        person.user_id
    );
    Err(ApiError::Unauthorized(
        "Person does not belong to user".to_string(),
    ))
}

/// Which write path is asking, so a refusal can give advice that fits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritePath {
    Create,
    /// `group_changes`: the edit points the transaction at a group it was not filed
    /// under before (#120).
    Update {
        group_changes: bool,
    },
}

/// Rule: while a split group is set, every split row is for a member of it.
///
/// A split for someone outside the group makes the group label describe a split it
/// does not match. The paths differ only in who is checked and who is exempt, so they
/// build the check differently and then share the rest.
#[derive(Debug, Clone)]
pub struct MembershipCheck {
    members: HashSet<Uuid>,
    person_ids: Vec<Uuid>,
    grandfathered: HashSet<Uuid>,
    path: WritePath,
}

impl MembershipCheck {
    /// A create checks every row it writes. There is no history, so nobody is exempt.
    pub fn for_create(members: &[Uuid], shares: &[SplitShare]) -> Self {
        Self {
            members: members.iter().copied().collect(),
            person_ids: shares.iter().map(|(person_id, _)| *person_id).collect(),
            grandfathered: HashSet::new(),
            path: WritePath::Create,
        }
    }

    /// An update checks the rows it is sent. People who ALREADY have a stored row are
    /// grandfathered: membership is edited independently of history, and removing
    /// someone from a group deliberately leaves past transactions alone, so their rows
    /// legitimately outlive their membership. Without the exemption, removing one
    /// member made every past transaction that used the group un-editable, because the
    /// UI resends the preserved rows on every edit.
    ///
    /// ⛔ BUT NOT WHEN THE GROUP ITSELF CHANGES (#120). Newly pointing a transaction at a
    /// group asserts the split belongs to it, so every row the transaction will end up
    /// with must be a member: the request's rows, or the stored ones when the PUT sends
    /// no `splits`. Exempting the stored rows there would exempt exactly the rows being
    /// checked. Re-sending the SAME group is not a change.
    pub fn for_update(
        members: &[Uuid],
        requested_person_ids: Option<Vec<Uuid>>,
        stored_rows: &[TransactionSplit],
        group_changes: bool,
    ) -> Self {
        let stored: Vec<Uuid> = stored_rows.iter().map(|row| row.person_id).collect();
        let person_ids = match requested_person_ids {
            Some(ids) => ids,
            None if group_changes => stored.clone(),
            None => Vec::new(),
        };
        let grandfathered = if group_changes {
            HashSet::new()
        } else {
            stored.into_iter().collect()
        };
        Self {
            members: members.iter().copied().collect(),
            person_ids,
            grandfathered,
            path: WritePath::Update { group_changes },
        }
    }

    /// The people the check refuses, in request order.
    pub fn strangers(&self) -> Vec<Uuid> {
        self.person_ids
            .iter()
            .copied()
            .filter(|person_id| {
                !self.members.contains(person_id) && !self.grandfathered.contains(person_id)
            })
            .collect()
    }

    /// The 422 for `names` (from [`stranger_name`]), worded for this path.
    pub fn refusal(&self, names: &[String]) -> ApiError {
        ApiError::Validation(stranger_message(names, self.path))
    }
}

/// The refusal text for split rows naming people outside the transaction's group. When
/// an update is what points the transaction at the group (#120), the rows may be ones
/// the owner did not send, so the advice is about the group assignment instead.
pub fn stranger_message(names: &[String], path: WritePath) -> String {
    let names = names.join(", ");
    match path {
        WritePath::Create => format!(
            "These people are not members of the split group: {names}. Add them to the \
             group, or omit the group, before splitting with them."
        ),
        WritePath::Update {
            group_changes: true,
        } => format!(
            "These people are not members of the split group: {names}. Add them to the group, \
             or remove their shares, before filing this transaction under it."
        ),
        WritePath::Update {
            group_changes: false,
        } => format!(
            "These people are not members of the split group: {names}. Add them to the group, \
             or clear the group, before splitting with them."
        ),
    }
}

/// How a refusal names a person: their name, or a neutral phrase if the record cannot
/// be read. A person the caller does not own is refused outright with the ownership
/// rule's 401, because the lookup is by id alone and would otherwise put another user's
/// data in the message (#174).
///
/// ⛔ NEVER PUT THE UUID IN THE MESSAGE. The owner cannot act on "a1b2c3d4-...", and it
/// is the kind of detail that ends up pasted into a screenshot. The id goes to the log,
/// where it is useful.
pub fn stranger_name(
    lookup: Result<Person, ApiError>,
    person_id: Uuid,
    user_id: Uuid,
) -> Result<String, ApiError> {
    match lookup {
        Ok(person) => {
            ensure_person_belongs(&person, user_id)?;
            Ok(person.name)
        }
        Err(_) => {
            tracing::warn!("split names person {person_id}, whose record could not be read");
            Ok("someone no longer in your people list".to_string())
        }
    }
}

/// Rule: a split's stored sign follows the transaction's direction.
///
/// - Expense (amount < 0): positive split, they owe you.
/// - Income (amount > 0): negative split, you owe them.
pub fn signed_share(transaction_amount: &BigDecimal, share: &BigDecimal) -> BigDecimal {
    if transaction_amount.is_positive() {
        -share.abs()
    } else {
        share.abs()
    }
}

/// Rule: the shares fit inside the amount, and both are whole cents.
///
/// The create DTO's validator runs the same `validate_splits_sum` first, so on create
/// this call can only agree with it. Update cannot use a DTO validator: when a PUT
/// omits `amount` or `splits`, the effective value is the stored one, which only the
/// service can see.
pub fn check_split_sum(shares: &[BigDecimal], amount: &BigDecimal) -> Result<(), ApiError> {
    crate::models::transaction_split::validate_splits_sum(shares, amount).map_err(|e| {
        ApiError::Validation(
            e.message
                .map(|m| m.to_string())
                .unwrap_or_else(|| "Invalid splits".to_string()),
        )
    })
}

/// Say that a transaction is a payment. Run [`check_payment`] once its splits are written.
pub fn store_payment(
    conn: &mut PgConnection,
    user_id: Uuid,
    transaction_id: Uuid,
    payment: &PaymentInfo,
) -> Result<(), ApiError> {
    if let Some(person_id) = payment.person_id {
        let person = repositories::person::find_by_id_conn(conn, person_id)?;
        ensure_person_belongs(&person, user_id)?;
    }
    repositories::payment::store_conn(
        conn,
        &Payment {
            transaction_id,
            person_id: payment.person_id,
        },
    )
}

/// Rule: a payment (#364) is money between an account of the user's own and other people,
/// and every cent of it settles somebody's balance.
///
/// Judged on what is stored, so run it after the last write of a transaction's amount,
/// account, splits or parts, in the same database transaction. Anything else passes.
pub fn check_payment(conn: &mut PgConnection, transaction_id: Uuid) -> Result<(), ApiError> {
    use crate::schema::{accounts, transactions};
    use diesel::prelude::*;

    if !repositories::payment::exists_conn(conn, transaction_id)? {
        return Ok(());
    }
    let refuse = |message: &str| Err(ApiError::Validation(message.to_string()));
    let (amount, account_type) = transactions::table
        .inner_join(accounts::table)
        .filter(transactions::id.eq(transaction_id))
        .select((transactions::amount, accounts::type_))
        .first::<(BigDecimal, AccountType)>(conn)?;
    if account_type == AccountType::Debt {
        return refuse("A payment needs an account of your own");
    }
    if repositories::transfer::find_transfer_by_transaction_id_conn(conn, transaction_id)?.is_some()
    {
        return refuse("A transfer between your own accounts can't be a payment");
    }
    if repositories::transaction_part::exist_conn(conn, transaction_id)? {
        return refuse(
            "A payment has no category, so it can't be divided between categories. Remove the \
             parts first.",
        );
    }

    let splits = repositories::transaction::list_splits_for_transaction_conn(conn, transaction_id)?;
    if splits.is_empty() {
        return refuse("Say whose balance the payment settles");
    }
    let total: BigDecimal = splits.iter().map(|split| split.amount.abs()).sum();
    if total != amount.abs() {
        return Err(ApiError::Validation(format!(
            "The payment is {}, but {} of it is assigned. The two must be the same.",
            money_string(&amount.abs()),
            money_string(&total)
        )));
    }
    if splits
        .iter()
        .any(|split| split.amount != signed_share(&amount, &split.amount))
    {
        return refuse("Send `splits` too when the money goes the other way");
    }
    Ok(())
}

/// The checks both paths run on `conn`, inside their database transaction and before
/// any split row is written: every person belongs to the caller, then group
/// membership. A refusal here rolls the whole write back.
pub fn check_split_rows(
    conn: &mut PgConnection,
    user_id: Uuid,
    shares: Option<&[SplitShare]>,
    membership: Option<&MembershipCheck>,
) -> Result<(), ApiError> {
    if let Some(shares) = shares {
        for (person_id, _) in shares {
            let person = repositories::person::find_by_id_conn(conn, *person_id)?;
            ensure_person_belongs(&person, user_id)?;
        }
    }

    if let Some(check) = membership {
        let strangers = check.strangers();
        if !strangers.is_empty() {
            let names: Vec<String> = strangers
                .into_iter()
                .map(|person_id| {
                    stranger_name(
                        repositories::person::find_by_id_conn(conn, person_id),
                        person_id,
                        user_id,
                    )
                })
                .collect::<Result<_, ApiError>>()?;
            return Err(check.refusal(&names));
        }
    }

    Ok(())
}

/// The split rows of ONE new transaction. Everything that creates a transaction with
/// splits builds this, runs [`Self::check`] before its first write and then
/// [`Self::write`], in one database transaction.
///
/// The default has no splits.
#[derive(Debug, Clone, Default)]
pub struct SplitPlan {
    user_id: Uuid,
    shares: Option<Vec<SplitShare>>,
    membership: Option<MembershipCheck>,
    sync_skipped: bool,
    links: Vec<SplitLinkInput>,
    payment: Option<PaymentInfo>,
}

impl SplitPlan {
    /// Applies the rules that need no database. `group_members` are those of the
    /// transaction's group, from [`resolve_group_members`].
    pub fn new(
        user_id: Uuid,
        inputs: Option<Vec<TransactionSplitInput>>,
        amount: &BigDecimal,
        group_members: Option<&[Uuid]>,
        sync_skipped: bool,
    ) -> Result<Self, ApiError> {
        let shares = split_shares(inputs)?;
        if let Some(shares) = &shares {
            let amounts: Vec<BigDecimal> = shares.iter().map(|(_, share)| share.clone()).collect();
            check_split_sum(&amounts, amount)?;
        }
        let membership = match (group_members, &shares) {
            (Some(members), Some(shares)) => Some(MembershipCheck::for_create(members, shares)),
            _ => None,
        };
        Ok(Self {
            user_id,
            shares,
            membership,
            sync_skipped,
            links: Vec::new(),
            payment: None,
        })
    }

    /// What to do with the split on each provider (#365). It is written with the split.
    pub fn with_links(self, links: Vec<SplitLinkInput>) -> Result<Self, ApiError> {
        if !links.is_empty() && self.sync_skipped {
            return Err(ApiError::Validation(
                "Send either skip_split_sync or split_links".to_string(),
            ));
        }
        if !links.is_empty() && self.is_empty() {
            return Err(ApiError::Validation(
                "split_links needs somebody to split with".to_string(),
            ));
        }
        Ok(Self { links, ..self })
    }

    /// Make it a payment (#364).
    pub fn with_payment(self, payment: Option<PaymentInfo>) -> Result<Self, ApiError> {
        if payment.is_some() && self.is_empty() {
            return Err(ApiError::Validation(
                "Say whose balance the payment settles".to_string(),
            ));
        }
        Ok(Self { payment, ..self })
    }

    /// For imports, where nobody is asked: money that came in and belongs to other people in
    /// full is a payment from them.
    pub fn or_repayment(self, amount: &BigDecimal, account_type: AccountType) -> Self {
        let shares = self.shares.iter().flatten();
        let total: BigDecimal = shares.map(|(_, share)| share.abs()).sum();
        if self.payment.is_some()
            || !is_between_people(amount, account_type, false)
            || total != *amount
        {
            return self;
        }
        Self {
            payment: Some(PaymentInfo { person_id: None }),
            ..self
        }
    }

    /// Nobody to split with.
    pub fn is_empty(&self) -> bool {
        self.shares.as_ref().is_none_or(Vec::is_empty)
    }

    /// The rules that read the database.
    pub fn check(&self, conn: &mut PgConnection) -> Result<(), ApiError> {
        check_split_rows(
            conn,
            self.user_id,
            self.shares.as_deref(),
            self.membership.as_ref(),
        )
    }

    /// Writes the rows of `transaction`. `None` when no splits were sent at all.
    pub fn write(
        self,
        conn: &mut PgConnection,
        transaction: &Transaction,
    ) -> Result<Option<Vec<TransactionSplit>>, ApiError> {
        let sync_skipped = self.sync_skipped;
        let (user_id, links, payment) = (self.user_id, self.links, self.payment);
        let splits = self
            .shares
            .map(|shares| {
                shares
                    .into_iter()
                    .map(|(person_id, share)| {
                        repositories::transaction::create_split_conn(
                            conn,
                            NewTransactionSplit {
                                transaction_id: transaction.id,
                                person_id,
                                amount: signed_share(&transaction.amount, &share),
                                sync_skipped,
                            },
                        )
                    })
                    .collect()
            })
            .transpose()?;
        if splits.as_ref().is_none_or(Vec::is_empty) {
            return Ok(splits);
        }
        if let Some(payment) = &payment {
            store_payment(conn, user_id, transaction.id, payment)?;
            check_payment(conn, transaction.id)?;
        }
        repositories::split_link_review::store_conn(conn, user_id, transaction.id, Some(&links))?;
        // Keeping it here marks the rows just written.
        repositories::transaction::list_splits_for_transaction_conn(conn, transaction.id).map(Some)
    }
}
