//! Integration tests for split groups.
//!
//! A split group is a named set of people a transaction can be split by, mapped onto
//! a group that already exists on a split provider so the pushed expense lands there.
//!
//! Two test styles, matching the house pattern in `test_split_sync.rs`:
//!
//! - **API style** drives the real endpoints (`POST /split-groups`,
//!   `POST /transactions`, `PUT /transactions/:id`) and then asserts on the DATABASE.
//!   Asserting the stored value rather than the response body is the whole point for
//!   the update path: `UpdateTransactionRequest` has no `deny_unknown_fields`, so
//!   a field the server does not know is accepted, dropped, and answered with a 200.
//!   A test that only checks the response would pass against that bug.
//! - **Service style** builds a fixture around `StubSplitProvider` and calls
//!   `SplitSyncService` directly, which is the only way to assert what was actually
//!   pushed (the `group_id` on the payload) without talking to Splitwise.

use crate::common::*;
use bigdecimal::BigDecimal;
use chrono::{DateTime, Utc};
use diesel::prelude::*;
use master_of_coin_backend::DbPool;
use master_of_coin_backend::models::bulk_sync::{SyncAction, SyncItem};
use master_of_coin_backend::models::debt_transaction_metadata::{
    CreateDebtTransactionRequest, ExpenseParticipantInput, UpdateExpenseDetailsRequest,
};
use master_of_coin_backend::models::split_group::{NewSplitGroup, NewSplitGroupMember};
use master_of_coin_backend::models::split_group_config::NewSplitGroupConfig;
use master_of_coin_backend::models::split_sync_record::SplitSyncRecord;
use master_of_coin_backend::models::transaction_split::NewTransactionSplit;
use master_of_coin_backend::repositories::split_sync_record::SplitSyncRecordRepository;
use master_of_coin_backend::schema::{
    split_group_configs, split_group_members, split_groups, transaction_splits, transactions,
};
use master_of_coin_backend::services::bulk_sync_service::execute_bulk_sync;
use master_of_coin_backend::services::debt_transaction_service;
use master_of_coin_backend::services::split_provider::{
    ExternalExpenseDetail, ExternalGroup, ExternalGroupMember, SplitProvider as SplitProviderImpl,
    StubSplitProvider,
};
use master_of_coin_backend::services::split_sync_service::SplitSyncService;
use master_of_coin_backend::services::transaction_service::{self, equal_member_shares};
use master_of_coin_backend::services::trash_purge_service;
use master_of_coin_backend::types::CurrencyCode;
use master_of_coin_backend::utils::encryption;
use master_of_coin_backend::{
    models::{NewSplitProvider, SplitProvider, person_split_config::NewPersonSplitConfig},
    schema::{person_split_configs, split_providers},
    types::SplitProviderType,
};
use serde_json::json;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use uuid::Uuid;

mod balance_check;
mod create_group;
mod debt_own_share;
mod default_account;
mod drift;
mod external_writes;
mod import_group;
mod import_splits;
mod link_choices;
mod match_preview;
mod part_paid;
mod payments;
mod pull;
mod push_currency;
mod repayments;
mod search_pages;
mod splitpro_pages;
mod splitpro_repayments;
pub(crate) mod splitpro_replies;
mod splitpro_token_log;
mod splitwise_friends;
mod splitwise_marker;
mod splitwise_token_log;

// ============================================================================
// Helpers
// ============================================================================

// ⛔ THERE WAS A LOCAL `get_test_db_pool()` HERE AND IT WAS THE DEFECT THIS PR CLAIMED TO
// HAVE FIXED. A module-local item SHADOWS a glob import, so `use crate::common::*` was
// silently overridden and every fixture in this file built its own `max_size(5)` pool with
// no `min_idle` — the exact eager-population timeout documented in `common/mod.rs`.
//
// `test_pool_builds() == 1` stayed green throughout, because the counter only increments
// inside the memoised initialiser. Its own doc comment concedes it cannot see a builder
// written elsewhere in the tests; this file was that elsewhere, in the same diff.
//
// Found by an independent cold review, not by the counter. Do not reintroduce it: take the
// pool from `crate::common` like every other test module.

/// The `split_group_id` actually stored on a transaction row.
///
/// Every update-path assertion goes through this rather than the response body.
fn stored_split_group_id(pool: &DbPool, transaction_id: Uuid) -> Option<Uuid> {
    let mut conn = pool.get().expect("Failed to get DB connection");
    transactions::table
        .find(transaction_id)
        .select(transactions::split_group_id)
        .first::<Option<Uuid>>(&mut conn)
        .expect("Transaction should exist")
}

/// Split rows stored for a transaction, as (person_id, amount) sorted by amount then
/// person, so comparisons are order-independent.
fn stored_splits(pool: &DbPool, transaction_id: Uuid) -> Vec<(Uuid, BigDecimal)> {
    let mut conn = pool.get().expect("Failed to get DB connection");
    let mut rows = transaction_splits::table
        .filter(transaction_splits::transaction_id.eq(transaction_id))
        .select((transaction_splits::person_id, transaction_splits::amount))
        .load::<(Uuid, BigDecimal)>(&mut conn)
        .expect("Failed to load splits");
    rows.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    rows
}

/// Stable split-row ids for a transaction, to prove an upsert preserved identity
/// (and therefore the sync records that hang off it) rather than recreating rows.
fn stored_split_ids(pool: &DbPool, transaction_id: Uuid) -> Vec<Uuid> {
    let mut conn = pool.get().expect("Failed to get DB connection");
    let mut ids = transaction_splits::table
        .filter(transaction_splits::transaction_id.eq(transaction_id))
        .select(transaction_splits::id)
        .load::<Uuid>(&mut conn)
        .expect("Failed to load split ids");
    ids.sort();
    ids
}

fn dec(value: &str) -> BigDecimal {
    BigDecimal::from_str(value).expect("Test decimal must parse")
}

// ============================================================================
// equal_member_shares: the pure share generator
// ============================================================================
//
// These need no database. They pin the two properties that matter: the division is
// by members PLUS the owner, and the shares reconcile to the total exactly.

/// A four-member group splits FIVE ways, because the owner pays a share too.
///
/// The payer is a member too: "Thai Massaaaaa" has five members
/// including him, so the split is five ways, not four. MOC stores a row only for the
/// other party (the payer's share is derived as `|amount| - sum(splits)` at push
/// time), so four rows of a fifth each IS a five-way split.
#[tokio::test]
async fn test_equal_member_shares_divides_by_members_plus_the_owner() {
    let shares = equal_member_shares(&dec("100.00"), 4);

    assert_eq!(shares.len(), 4, "One share per member, never for the owner");
    for share in &shares {
        assert_eq!(
            share,
            &dec("20.00"),
            "100.00 across 4 members + owner is 20.00 each, not 25.00"
        );
    }

    let members_total: BigDecimal = shares.iter().sum();
    let owner_share = dec("100.00") - &members_total;
    assert_eq!(
        owner_share,
        dec("20.00"),
        "The owner's derived share must equal everyone else's"
    );
}

/// Odd cents reconcile exactly, with the payer keeping the lighter share.
#[tokio::test]
async fn test_equal_member_shares_leaves_the_payer_lightest_on_odd_cents() {
    // 100.01 over 5 ways is 20.002 each; members take 20.01, payer keeps 19.97.
    let shares = equal_member_shares(&dec("100.01"), 4);
    assert!(shares.iter().all(|s| s == &dec("20.01")));
    let members_total: BigDecimal = shares.iter().sum();
    assert_eq!(members_total, dec("80.04"));
    assert_eq!(
        dec("100.01") - &members_total,
        dec("19.97"),
        "The payer absorbs the shortfall, never the surplus"
    );

    // 100.04 over 5 ways is 20.008 each; members take 20.01, payer keeps 20.00.
    let shares = equal_member_shares(&dec("100.04"), 4);
    assert!(shares.iter().all(|s| s == &dec("20.01")));
    let members_total: BigDecimal = shares.iter().sum();
    assert_eq!(dec("100.04") - &members_total, dec("20.00"));
}

/// The rounding PROPERTIES hold across a sweep, rather than a bound that cannot fail.
///
/// Four things this pins that an example cannot: members are exactly equal to each
/// other, the payer is never heavier than a member, nobody's share goes negative, and
/// the shares reconcile to the total exactly.
///
/// Two loops on purpose, because the strict property is only true at cent
/// granularity. Stored amounts are `DECIMAL(19,2)`, so the first loop sweeps exact-cent
/// totals and asserts the rule strictly. The second feeds SUB-CENT totals and allows the
/// payer to be heavier by exactly the truncated tail: that tail has to land somewhere, and
/// the payer is the only safe place for it (charging members for precision the ledger will
/// not store would be worse).
///
/// ⛔ THE SECOND LOOP'S ORIGINAL JUSTIFICATION IS NO LONGER TRUE. It read "the create path
/// accepts `amount` as a bare `f64` with no decimal-place validation" -- that stopped being
/// the case when the DTO moved to `BigDecimal` behind `deserialize_money`, which refuses
/// anything finer than two decimals. A sub-cent `amount` can no longer reach this function
/// through the API at all.
///
/// ⇒ The loop is KEPT anyway, and deliberately: `equal_member_shares` takes a `BigDecimal`
/// and is callable with any scale, so the property is worth pinning at the function's real
/// boundary rather than at the one its current callers happen to respect. ⛔ But the reason
/// is now "defence in depth", not "the API lets this through" -- and the difference matters,
/// because the old wording would send a reader looking for a validation hole that is closed.
#[tokio::test]
async fn test_equal_member_shares_properties_hold_across_a_sweep() {
    let zero = dec("0");

    // ---- Exact cents: the rule holds strictly ----------------------------------
    //
    // ⛔ WIDENED FROM 1..=8 x 0..400 TO 1..=12 x 0..2000 ON 2026-12-12.
    //
    // A second sweep was written in `test_split_vector.rs` covering this wider range, and it
    // asserted logger-pays-least UNCONDITIONALLY -- which is false in the floor band, so it
    // would have failed the first time it ran. It was deleted rather than repaired, because
    // repairing it would have left two copies of one rule with the newer copy being the wrong
    // one. ⇒ Its only real contribution was the range, so the range came here instead.
    for member_count in 1..=12usize {
        for cents in 0..2000i64 {
            let total = BigDecimal::from(cents) / BigDecimal::from(100);
            let shares = equal_member_shares(&total, member_count);
            assert_eq!(shares.len(), member_count);

            let members_total: BigDecimal = shares.iter().sum();
            let payer_share = &total - &members_total;

            for share in &shares {
                assert_eq!(
                    share, &shares[0],
                    "Members must be equal for {} over {} members",
                    total, member_count
                );
            }
            assert!(
                payer_share >= zero,
                "Payer share went negative for {} over {} members: {}",
                total,
                member_count,
                payer_share
            );
            assert_eq!(
                &members_total + &payer_share,
                total,
                "Shares must reconcile exactly for {} over {} members",
                total,
                member_count
            );

            // The policy direction: the person who logs pays the LEAST.
            //
            // Exempt in the degenerate band, where the ceiling share would exceed the
            // whole bill so the floor is used and the payer is unavoidably heavier. You
            // cannot give nine people a penny each out of one penny AND keep them equal.
            //
            // ⛔ THE THRESHOLD IS A FUNCTION OF MEMBER COUNT, NOT THE CONSTANT 1.00.
            //
            // This read `if total >= dec("1.00")` while the loop stopped at 8 members, and
            // the two facts were load-bearing together: the band's top is `m*m - m - 1`
            // cents, which is 0.55 at eight and stays under 1.00 only up to ten.
            // ⇒ Measured, every member count, cents 0..2000:
            //      2 -> 0.01    4 -> 0.11    8 -> 0.55   10 -> 0.89
            //     11 -> **1.09**            12 -> **1.31**
            // So widening this loop to 12 under the old constant would have failed on a
            // correct rule, and the constant gave no hint that it was tied to the bound
            // above it. The guard below misclassifies **0 of 26,013** swept cases.
            let band_top_cents = (member_count * member_count - member_count) as i64;
            if cents >= band_top_cents {
                assert!(
                    payer_share <= shares[0],
                    "Payer must never pay more than a member ({} vs {}) for {} over {} members",
                    payer_share,
                    shares[0],
                    total,
                    member_count
                );
            } else {
                // ⛔ AND THE GAP BOUND IS DERIVED TOO, NOT FITTED.
                //
                // It was `<= dec("0.08")`, which also held only to 8 members. The worst case
                // is every member flooring to 0.00 and the payer absorbing the entire bill,
                // which caps the gap at `members - 1` cents -- and that is TIGHT, reached
                // exactly at a total of `members - 1` cents (0.11 across 12 members: each
                // 0.00, payer 0.11). Measured: 0 of 26,013 cases exceed it.
                let max_gap = BigDecimal::from(member_count as i64 - 1) / BigDecimal::from(100);
                assert!(
                    &payer_share - &shares[0] <= max_gap,
                    "In the degenerate band the payer may be heavier by at most {} \
                     ({} vs {}) for {} over {} members",
                    max_gap,
                    payer_share,
                    shares[0],
                    total,
                    member_count
                );
            }
        }
    }

    // ---- Sub-cent input: the tail falls to the payer, and only the tail ---------
    let tails = [4i64, 5, 6, 900, 999];
    for member_count in 1..=8usize {
        for cents in 100..400i64 {
            for tail in tails {
                let total = BigDecimal::from(cents * 1000 + tail) / BigDecimal::from(100_000);
                let shares = equal_member_shares(&total, member_count);

                let members_total: BigDecimal = shares.iter().sum();
                let payer_share = &total - &members_total;

                for share in &shares {
                    assert_eq!(share, &shares[0], "Members must be equal for {}", total);
                }
                assert!(
                    payer_share >= zero,
                    "Payer share went negative for {}: {}",
                    total,
                    payer_share
                );
                assert_eq!(
                    &members_total + &payer_share,
                    total,
                    "Shares must reconcile exactly for {}",
                    total
                );
                // The payer may exceed a member share ONLY by the sub-cent tail that
                // truncation moved onto them, never by a whole penny.
                assert!(
                    &payer_share - &shares[0] < dec("0.01"),
                    "The payer may only absorb the sub-cent tail ({} vs {}) for {}",
                    payer_share,
                    shares[0],
                    total
                );
            }
        }
    }
}

/// A sub-cent tail is truncated into whole cents before the split, so it cannot be
/// invented into a member's share.
///
/// Reachable despite the column being `DECIMAL(19,2)`: `CreateTransactionRequest.amount`
/// is a bare `f64` with no decimal-place validation, so a request can carry 1.00999.
/// The tail falls to the payer, which is the safe direction: the alternative inflates
/// what the others are billed based on precision the ledger will not even store.
#[tokio::test]
async fn test_equal_member_shares_truncates_sub_cent_input() {
    // 1.00999 -> 100 whole cents, over 5 ways is 20 each.
    let shares = equal_member_shares(&dec("1.00999"), 4);
    for share in &shares {
        assert_eq!(
            share,
            &dec("0.20"),
            "The fractional cent must be truncated, not rounded into a member's share"
        );
    }
    let members_total: BigDecimal = shares.iter().sum();
    assert_eq!(members_total, dec("0.80"));
    assert!(
        members_total <= dec("1.00999"),
        "Members must never be charged more than the total"
    );
}

/// A group with no members yields no rows rather than an error or a divide by zero.
#[tokio::test]
async fn test_equal_member_shares_handles_an_empty_group() {
    assert!(equal_member_shares(&dec("50.00"), 0).is_empty());
}

// ============================================================================
// Service-style fixture: asserts what was actually PUSHED
// ============================================================================

/// A user with an account, a split group whose members are mapped to a stub provider,
/// and a `SplitSyncService` wired to that stub.
struct GroupFixture {
    pool: DbPool,
    account_id: Uuid,
    category_id: Uuid,
    group_id: Uuid,
    /// Member people, in the order they were added to the group.
    person_ids: Vec<Uuid>,
    payer_external_id: String,
    member_external_ids: Vec<String>,
    provider_id: Uuid,
    service: SplitSyncService,
    stub: Arc<StubSplitProvider>,
    user_id: Uuid,
    _cleanup: UserCleanup,
}

/// How the fixture's provider group should be shaped on the provider side.
enum ProviderGroupShape {
    /// Group exists and contains the owner plus every member. The happy path.
    Complete,
    /// Group exists but omits the member at this index: the "MOC member is not in the
    /// Splitwise group" case.
    MissingMember(usize),
    /// Group exists but the owner is not in it.
    MissingOwner,
    /// Group exists, contains the owner and every member, AND an extra person who is
    /// in no MOC group. The membership check must tolerate this.
    WithStranger,
    /// The provider cannot list groups at all (the SplitPro shape).
    NotSupported,
}

struct GroupFixtureOptions {
    provider_type: SplitProviderType,
    currency: CurrencyCode,
    member_count: usize,
    /// Members at these indices get NO `person_split_configs` row, reproducing the
    /// four live people who have no mapping on any provider.
    unmapped_members: Vec<usize>,
    /// Whether to store a `split_group_configs` mapping at all.
    map_group: bool,
    shape: ProviderGroupShape,
}

impl Default for GroupFixtureOptions {
    fn default() -> Self {
        Self {
            provider_type: SplitProviderType::Splitwise,
            currency: CurrencyCode::Eur,
            member_count: 4,
            unmapped_members: Vec::new(),
            map_group: true,
            shape: ProviderGroupShape::Complete,
        }
    }
}

/// The external group id the fixture maps onto. Shaped like a real Splitwise id.
const EXTERNAL_GROUP_ID: &str = "103140176";

fn setup_group_fixture(options: GroupFixtureOptions) -> GroupFixture {
    let pool = get_test_db_pool();
    let mut conn = pool.get().expect("Failed to get DB connection");

    let user = UserFactory::new().build(&mut conn);
    let account = AccountFactory::new(user.id)
        .name("Group Account")
        .currency(options.currency)
        .build(&mut conn);
    let category = CategoryFactory::new(user.id)
        .name("Group Category")
        .build(&mut conn);

    let payer_external_id = "900001".to_string();

    let credentials = match options.provider_type {
        SplitProviderType::Splitwise => json!({
            "splitwise_user_id": 900001,
            "splitwise_user_name": "Group Payer",
            "api_key": "stub-token",
        }),
        SplitProviderType::SplitPro => json!({
            "splitpro_user_id": 900001,
            "splitpro_user_name": "Group Payer",
            "api_key": "stub-token",
        }),
    };
    let encrypted = encryption::encrypt_credentials(&credentials)
        .expect("ENCRYPTION_KEY must be set for split group tests");

    let provider = diesel::insert_into(split_providers::table)
        .values(&NewSplitProvider {
            user_id: user.id,
            provider_type: options.provider_type,
            credentials: json!({"encrypted": encrypted}),
            is_active: true,
        })
        .get_result::<SplitProvider>(&mut conn)
        .expect("Failed to create split provider");

    // The group itself.
    let group = diesel::insert_into(split_groups::table)
        .values(&NewSplitGroup {
            user_id: user.id,
            name: format!("Thai Massaaaaa {}", Uuid::new_v4()),
        })
        .get_result::<master_of_coin_backend::models::SplitGroup>(&mut conn)
        .expect("Failed to create split group");

    // Members: MOC people, mapped to the provider unless the test asked otherwise.
    let mut person_ids = Vec::with_capacity(options.member_count);
    let mut member_external_ids = Vec::with_capacity(options.member_count);
    for index in 0..options.member_count {
        let person = PersonFactory::new(user.id)
            .name(&format!("Group Member {}", index + 1))
            .build(&mut conn);
        let external_user_id = format!("member-{}-{}", index, Uuid::new_v4());

        diesel::insert_into(split_group_members::table)
            .values(&NewSplitGroupMember {
                split_group_id: group.id,
                person_id: person.id,
            })
            .execute(&mut conn)
            .expect("Failed to add group member");

        if !options.unmapped_members.contains(&index) {
            diesel::insert_into(person_split_configs::table)
                .values(&NewPersonSplitConfig {
                    person_id: person.id,
                    split_provider_id: provider.id,
                    external_user_id: external_user_id.clone(),
                })
                .execute(&mut conn)
                .expect("Failed to map group member");
        }

        person_ids.push(person.id);
        member_external_ids.push(external_user_id);
    }

    if options.map_group {
        diesel::insert_into(split_group_configs::table)
            .values(&NewSplitGroupConfig {
                split_group_id: group.id,
                split_provider_id: provider.id,
                external_group_id: EXTERNAL_GROUP_ID.to_string(),
            })
            .execute(&mut conn)
            .expect("Failed to map split group to provider group");
    }
    drop(conn);

    // The provider side.
    let stub = Arc::new(StubSplitProvider::new(options.provider_type));
    match options.shape {
        ProviderGroupShape::NotSupported => {}
        ref shape => {
            let mut members: Vec<ExternalGroupMember> = Vec::new();
            if !matches!(shape, ProviderGroupShape::MissingOwner) {
                members.push(ExternalGroupMember {
                    external_user_id: payer_external_id.clone(),
                    first_name: "Group".to_string(),
                    last_name: "Payer".to_string(),
                });
            }
            for (index, external_user_id) in member_external_ids.iter().enumerate() {
                if matches!(shape, ProviderGroupShape::MissingMember(missing) if *missing == index)
                {
                    continue;
                }
                members.push(ExternalGroupMember {
                    external_user_id: external_user_id.clone(),
                    first_name: "Group".to_string(),
                    last_name: format!("Member{}", index + 1),
                });
            }
            if matches!(shape, ProviderGroupShape::WithStranger) {
                members.push(ExternalGroupMember {
                    external_user_id: "999999".to_string(),
                    first_name: "Someone".to_string(),
                    last_name: "Else".to_string(),
                });
            }
            stub.seed_group(ExternalGroup {
                external_group_id: EXTERNAL_GROUP_ID.to_string(),
                name: "Thai Massaaaaa".to_string(),
                members,
            });
        }
    }

    let mut providers: HashMap<SplitProviderType, Arc<dyn SplitProviderImpl>> = HashMap::new();
    let provider_impl: Arc<dyn SplitProviderImpl> = stub.clone();
    providers.insert(options.provider_type, provider_impl);

    GroupFixture {
        pool: pool.clone(),
        account_id: account.id,
        category_id: category.id,
        group_id: group.id,
        person_ids,
        payer_external_id,
        member_external_ids,
        provider_id: provider.id,
        service: SplitSyncService::with_providers(pool.clone(), providers),
        stub,
        user_id: user.id,
        _cleanup: UserCleanup {
            pool,
            user_id: user.id,
        },
    }
}

impl GroupFixture {
    /// Insert a transaction labelled with the group, plus one split row per member at
    /// an equal share. Written straight to the database so no implicit sync fires.
    fn add_group_transaction(&self, title: &str, amount: &str, date: &str) -> Uuid {
        self.add_transaction_with_group(title, amount, date, Some(self.group_id), &self.person_ids)
    }

    fn add_transaction_with_group(
        &self,
        title: &str,
        amount: &str,
        date: &str,
        group_id: Option<Uuid>,
        split_people: &[Uuid],
    ) -> Uuid {
        let mut conn = self.pool.get().expect("Failed to get DB connection");

        let parsed_date = DateTime::parse_from_rfc3339(date)
            .expect("Test date must be valid RFC 3339")
            .with_timezone(&Utc);

        let transaction = TransactionFactory::new(self.user_id, self.account_id)
            .category_id(self.category_id)
            .title(title)
            .amount(amount)
            .date(parsed_date)
            .build(&mut conn);

        if let Some(group_id) = group_id {
            diesel::update(transactions::table.find(transaction.id))
                .set(transactions::split_group_id.eq(group_id))
                .execute(&mut conn)
                .expect("Failed to label transaction with group");
        }

        let total = BigDecimal::from_str(amount).expect("Test amount must parse");
        let shares = equal_member_shares(&total, split_people.len());
        for (person_id, share) in split_people.iter().zip(shares) {
            diesel::insert_into(transaction_splits::table)
                .values(&NewTransactionSplit {
                    transaction_id: transaction.id,
                    person_id: *person_id,
                    amount: share,
                    sync_skipped: false,
                })
                .execute(&mut conn)
                .expect("Failed to create transaction split");
        }

        transaction.id
    }

    fn linked_expense_id(&self, transaction_id: Uuid) -> Option<String> {
        SplitSyncRecordRepository::find_by_transaction_id(&self.pool, transaction_id)
            .expect("Failed to load sync records")
            .into_iter()
            .find_map(|record| record.external_expense_id)
    }

    /// Remove a person from the group, leaving every transaction alone.
    /// Create a second split group whose members are entirely different people, all
    /// mapped to the same provider and all present in the same provider group.
    ///
    /// Returns (group_id, person_ids).
    fn add_disjoint_group(&self, member_count: usize) -> (Uuid, Vec<Uuid>) {
        let mut conn = self.pool.get().expect("Failed to get DB connection");

        let group = diesel::insert_into(split_groups::table)
            .values(&NewSplitGroup {
                user_id: self.user_id,
                name: format!("Disjoint {}", Uuid::new_v4()),
            })
            .get_result::<master_of_coin_backend::models::SplitGroup>(&mut conn)
            .expect("Failed to create disjoint split group");

        let mut person_ids = Vec::with_capacity(member_count);
        let mut externals = Vec::with_capacity(member_count);
        for index in 0..member_count {
            let person = PersonFactory::new(self.user_id)
                .name(&format!("Disjoint Member {}", index + 1))
                .build(&mut conn);
            let external_user_id = format!("disjoint-{}-{}", index, Uuid::new_v4());

            diesel::insert_into(split_group_members::table)
                .values(&NewSplitGroupMember {
                    split_group_id: group.id,
                    person_id: person.id,
                })
                .execute(&mut conn)
                .expect("Failed to add disjoint member");
            diesel::insert_into(person_split_configs::table)
                .values(&NewPersonSplitConfig {
                    person_id: person.id,
                    split_provider_id: self.provider_id,
                    external_user_id: external_user_id.clone(),
                })
                .execute(&mut conn)
                .expect("Failed to map disjoint member");

            person_ids.push(person.id);
            externals.push(external_user_id);
        }

        diesel::insert_into(split_group_configs::table)
            .values(&NewSplitGroupConfig {
                split_group_id: group.id,
                split_provider_id: self.provider_id,
                external_group_id: EXTERNAL_GROUP_ID.to_string(),
            })
            .execute(&mut conn)
            .expect("Failed to map disjoint group");
        drop(conn);

        // The provider group must contain them too, or the push is refused for an
        // unrelated reason and the test would prove nothing.
        self.stub.add_members_to_group(
            EXTERNAL_GROUP_ID,
            externals
                .iter()
                .enumerate()
                .map(|(index, id)| ExternalGroupMember {
                    external_user_id: id.clone(),
                    first_name: "Disjoint".to_string(),
                    last_name: format!("Member{}", index + 1),
                })
                .collect(),
        );

        (group.id, person_ids)
    }

    /// Create a group from people who already exist in this fixture.
    ///
    /// Distinct from `add_disjoint_group`, which mints new people: here the overlap
    /// with the original group is the point.
    fn add_group_of(&self, members: &[Uuid]) -> Uuid {
        let mut conn = self.pool.get().expect("Failed to get DB connection");
        let group = diesel::insert_into(split_groups::table)
            .values(&NewSplitGroup {
                user_id: self.user_id,
                name: format!("Subset {}", Uuid::new_v4()),
            })
            .get_result::<master_of_coin_backend::models::SplitGroup>(&mut conn)
            .expect("Failed to create subset group");
        for person_id in members {
            diesel::insert_into(split_group_members::table)
                .values(&NewSplitGroupMember {
                    split_group_id: group.id,
                    person_id: *person_id,
                })
                .execute(&mut conn)
                .expect("Failed to add subset member");
        }
        diesel::insert_into(split_group_configs::table)
            .values(&NewSplitGroupConfig {
                split_group_id: group.id,
                split_provider_id: self.provider_id,
                external_group_id: EXTERNAL_GROUP_ID.to_string(),
            })
            .execute(&mut conn)
            .expect("Failed to map subset group");
        group.id
    }

    /// Point one split row at a specific external expense, so a test can build a
    /// transaction whose rows reference two different expenses on one provider.
    fn link_split_to_expense(&self, person_id: Uuid, transaction_id: Uuid, expense_id: &str) {
        let split_id = {
            let mut conn = self.pool.get().expect("Failed to get DB connection");
            transaction_splits::table
                .filter(transaction_splits::transaction_id.eq(transaction_id))
                .filter(transaction_splits::person_id.eq(person_id))
                .select(transaction_splits::id)
                .first::<Uuid>(&mut conn)
                .expect("That person should have a split row")
        };
        SplitSyncRecordRepository::create(
            &self.pool,
            master_of_coin_backend::models::split_sync_record::NewSplitSyncRecord {
                transaction_split_id: split_id,
                split_provider_id: self.provider_id,
                external_expense_id: Some(expense_id.to_string()),
                sync_status: "synced".to_string(),
                last_sync_at: Some(Utc::now()),
                last_error: None,
                retry_count: 0,
            },
        )
        .expect("Failed to link split to expense");
    }

    /// Switch the group AND say what the splits become, which is the only way to replace
    /// rows now.
    ///
    /// ⛔ WHY THIS SENDS `splits` EXPLICITLY, AND WHY ITS PREDECESSOR WAS DELETED.
    ///
    /// There used to be a `switch_group_via_update` here that sent a group and nothing else.
    /// Until 2026-12-12 that made the server derive a row per member, which is what the
    /// provider tests below were really exercising. The owner's ruling deleted every
    /// derivation arm, so that call became a **label write that touches no rows** -- it still
    /// returned `Ok`, so every test built on it silently stopped reproducing its own premise
    /// while continuing to pass.
    ///
    /// ⇒ It was deleted rather than left in place with a warning. A helper that compiles,
    /// returns `Ok` and does nothing is worse than dead code: the next author reaching for
    /// "switch a group in an update" would find the plausible name, use it, and write a test
    /// that passes while exercising nothing.
    ///
    /// ⇒ And the HAZARD did not go away with the trigger: a client can still replace every row
    /// by sending `splits` for different people, and the sync record still has to carry
    /// forward or the remote expense is orphaned. **This helper is that route**, so the tests
    /// keep their subject and only change how they reach it.
    ///
    /// Calls `transaction_service::update_transaction` with a JSON-deserialised request rather
    /// than writing rows directly. An earlier fixture did raw Diesel inserts and deletes,
    /// bypassing the service entirely, so it exercised none of the logic it was meant to test
    /// and would have reported a fix as working when the fix was never reached.
    async fn switch_group_with_splits(
        &self,
        transaction_id: Uuid,
        group_id: Uuid,
        splits: &[(Uuid, &str)],
    ) -> Result<(), master_of_coin_backend::errors::ApiError> {
        let splits_json: Vec<serde_json::Value> = splits
            .iter()
            .map(|(person_id, amount)| json!({"person_id": person_id, "amount": amount}))
            .collect();
        let request: master_of_coin_backend::models::UpdateTransactionRequest =
            serde_json::from_value(json!({
                "split_group_id": group_id,
                "splits": splits_json,
            }))
            .expect("Update request must deserialize");

        master_of_coin_backend::services::transaction_service::update_transaction(
            &self.pool,
            transaction_id,
            self.user_id,
            request,
        )
        .await
        .map(|_| ())
    }

    fn remove_member(&self, person_id: Uuid) {
        let mut conn = self.pool.get().expect("Failed to get DB connection");
        diesel::delete(
            split_group_members::table
                .filter(split_group_members::split_group_id.eq(self.group_id))
                .filter(split_group_members::person_id.eq(person_id)),
        )
        .execute(&mut conn)
        .expect("Failed to remove group member");
    }
}

// ============================================================================
// Create matrix
// ============================================================================

/// A group of five pushes ONE expense carrying the mapped group id, with five users
/// each owing a fifth.
///
/// This is the acceptance case: the expense has to land in the Splitwise group, not
/// in the "Non-group expenses" bucket, which is where every expense went while
/// `split_sync_service.rs` hardcoded `group_id: None`.
#[tokio::test]
async fn test_group_split_pushes_the_mapped_group_id_with_every_member() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let transaction = fx.add_group_transaction("Thai massage", "-100.00", "2026-12-01T12:00:00Z");
    let result = fx
        .service
        .send_split(transaction)
        .await
        .expect("Sync should succeed");

    assert_eq!(result["status"], "created");
    assert_eq!(fx.stub.created_count(), 1);

    assert_eq!(
        fx.stub.created_group_ids(),
        vec![Some(103_140_176_i64)],
        "The pushed expense must carry the mapped provider group id"
    );

    let created = fx.stub.created();
    let pushed = created.first().expect("One expense should be pushed");
    assert_eq!(pushed.cost, "100.00");

    assert_eq!(
        pushed.users.len(),
        5,
        "Four members plus the payer is a FIVE-way split"
    );
    for user in &pushed.users {
        assert_eq!(
            user.owed_share, "20.00",
            "Every participant including the payer owes a fifth"
        );
    }

    let payer = pushed
        .users
        .iter()
        .find(|user| user.external_user_id == fx.payer_external_id)
        .expect("The payer must be in the pushed expense");
    assert_eq!(payer.paid_share, "100.00", "The payer paid the whole bill");

    for external_user_id in &fx.member_external_ids {
        assert!(
            pushed
                .users
                .iter()
                .any(|user| &user.external_user_id == external_user_id),
            "Member {} is missing from the pushed expense",
            external_user_id
        );
    }
}

/// Odd cents reconcile exactly in a real push: the shares sum to the cost.
#[tokio::test]
async fn test_group_split_reconciles_odd_cents_in_the_pushed_expense() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    // 100.03 over five ways: members take the ceiling 20.01, payer keeps 19.99.
    // (The logger pays the LEAST, so the odd cents go to the members, not to him. An
    // earlier version of this comment said "20.00 each, 3 cents to the payer", which is
    // the retired smaller-half rule and contradicts the assertion below it.)
    let transaction = fx.add_group_transaction("Odd cents", "-100.03", "2026-12-01T12:00:00Z");
    fx.service
        .send_split(transaction)
        .await
        .expect("Sync should succeed");

    let created = fx.stub.created();
    let pushed = created.first().expect("One expense should be pushed");

    let owed_total: BigDecimal = pushed.users.iter().map(|user| dec(&user.owed_share)).sum();
    assert_eq!(
        owed_total,
        dec("100.03"),
        "Owed shares must sum EXACTLY to the cost, with no lost or invented cent"
    );

    let payer = pushed
        .users
        .iter()
        .find(|user| user.external_user_id == fx.payer_external_id)
        .expect("The payer must be present");
    // 100.03 over five ways: members take the ceiling 20.01 each (80.04) and the payer
    // keeps 19.99, the smallest share.
    assert_eq!(
        payer.owed_share, "19.99",
        "The payer keeps the smallest share; the others stay equal to each other"
    );
    for user in pushed
        .users
        .iter()
        .filter(|user| user.external_user_id != fx.payer_external_id)
    {
        assert_eq!(user.owed_share, "20.01", "Members must be equal");
    }
}

/// A member with no provider mapping REFUSES the push instead of silently dropping
/// their share.
///
/// Without the group check this is a money bug, not a no-op: `group_splits_by_provider`
/// drops the unmapped split, `cost` stays the full amount, and the payer's owed share
/// is computed as the remainder, so the missing person's share rolls onto the payer
/// and the sync is recorded as `Synced`. Four live people (Anaswara, Radhika, Sharina,
/// Snehith) have no mapping on any provider, so this case is reachable today.
#[tokio::test]
async fn test_group_member_without_provider_mapping_refuses_the_push() {
    let fx = setup_group_fixture(GroupFixtureOptions {
        unmapped_members: vec![2],
        ..Default::default()
    });

    let transaction =
        fx.add_group_transaction("Unmapped member", "-100.00", "2026-12-01T12:00:00Z");
    let error = fx
        .service
        .send_split(transaction)
        .await
        .expect_err("A group with an unmapped member must not sync");

    let message = error.to_string();
    assert!(
        message.contains("Group Member 3"),
        "The error must name the person who cannot be pushed, got: {}",
        message
    );
    assert_eq!(
        fx.stub.created_count(),
        0,
        "Nothing may be pushed when a member cannot be represented"
    );
}

/// A MOC member who is not in the mapped provider group is blocked with a clear error.
#[tokio::test]
async fn test_member_absent_from_the_provider_group_is_blocked() {
    let fx = setup_group_fixture(GroupFixtureOptions {
        shape: ProviderGroupShape::MissingMember(1),
        ..Default::default()
    });

    let transaction = fx.add_group_transaction("Absent member", "-100.00", "2026-12-01T12:00:00Z");
    let error = fx
        .service
        .send_split(transaction)
        .await
        .expect_err("A member missing from the provider group must block the push");

    let message = error.to_string();
    assert!(
        message.contains("not in the provider group"),
        "The error must say what is wrong, got: {}",
        message
    );
    assert!(
        message.contains(&fx.member_external_ids[1]),
        "The error must identify the missing member, got: {}",
        message
    );
    assert_eq!(fx.stub.created_count(), 0);
}

/// The OWNER being absent from the provider group is blocked too.
///
/// The owner is a participant in every group split (their share is the remainder MOC
/// never stores), so an expense filed into a group they are not in would be wrong
/// even though every stored split row is fine.
#[tokio::test]
async fn test_owner_absent_from_the_provider_group_is_blocked() {
    let fx = setup_group_fixture(GroupFixtureOptions {
        shape: ProviderGroupShape::MissingOwner,
        ..Default::default()
    });

    let transaction = fx.add_group_transaction("Absent owner", "-100.00", "2026-12-01T12:00:00Z");
    let error = fx
        .service
        .send_split(transaction)
        .await
        .expect_err("The owner missing from the provider group must block the push");

    assert!(
        error
            .to_string()
            .contains("not a member of the provider group"),
        "got: {}",
        error
    );
    assert_eq!(fx.stub.created_count(), 0);
}

/// A provider that cannot list its groups blocks a mapped group rather than pushing
/// an unvalidated one.
#[tokio::test]
async fn test_provider_without_group_listing_blocks_a_mapped_group() {
    let fx = setup_group_fixture(GroupFixtureOptions {
        provider_type: SplitProviderType::SplitPro,
        shape: ProviderGroupShape::NotSupported,
        ..Default::default()
    });

    let transaction =
        fx.add_group_transaction("No group listing", "-100.00", "2026-12-01T12:00:00Z");
    let error = fx
        .service
        .send_split(transaction)
        .await
        .expect_err("An unverifiable group mapping must block the push");

    assert!(
        error.to_string().contains("cannot list its groups"),
        "got: {}",
        error
    );
    assert_eq!(fx.stub.created_count(), 0);
}

/// The membership check is ONE-DIRECTIONAL: the provider group may contain people the
/// MOC group does not.
///
/// This is load-bearing rather than incidental. The owner is an implicit member of
/// every MOC group and is never stored as a member row, so a MOC group of four people
/// legitimately maps onto a Splitwise group of FIVE. If the check were symmetric it
/// would reject the real "Thai Massaaaaa" group for having that fifth member. It must
/// also tolerate an unrelated extra person, because a shared Splitwise group is not
/// owned by MOC and anyone can be added to it.
#[tokio::test]
async fn test_provider_group_may_contain_people_the_moc_group_does_not() {
    let fx = setup_group_fixture(GroupFixtureOptions {
        shape: ProviderGroupShape::WithStranger,
        ..Default::default()
    });

    let transaction = fx.add_group_transaction("Extra member", "-100.00", "2026-12-01T12:00:00Z");
    let result = fx
        .service
        .send_split(transaction)
        .await
        .expect("An extra person in the provider group must not block the push");

    assert_eq!(result["status"], "created");
    assert_eq!(
        fx.stub.created_group_ids(),
        vec![Some(103_140_176_i64)],
        "The expense must still land in the mapped group"
    );

    let created = fx.stub.created();
    let pushed = created.first().expect("One expense should be pushed");
    assert_eq!(
        pushed.users.len(),
        5,
        "The expense carries the four members plus the payer, NOT the provider group's \
         extra person: membership of the split comes from MOC, not from the provider"
    );
    assert!(
        !pushed
            .users
            .iter()
            .any(|user| user.external_user_id == "999999"),
        "The provider group's extra person must not be billed"
    );
}

/// On an odd total the PAYER takes the SMALLEST share, and the members stay equal.
///
/// The rule: the person who logs the transaction pays the least. Worked case, EUR
/// 618.79 split five ways, is 123.758 each. The four members each take the ceiling,
/// 123.76, summing to 495.04, and the payer keeps 618.79 - 495.04 = **123.75**.
///
/// This replaces an earlier version of this test that asserted the exact opposite and
/// was therefore pinning the defect. Members take the ceiling rather than the spare
/// pennies being handed out one at a time, so the four others stay equal to each other.
#[tokio::test]
async fn test_odd_total_gives_the_payer_the_smallest_share() {
    let shares = equal_member_shares(&dec("618.79"), 4);

    for share in &shares {
        assert_eq!(
            share,
            &dec("123.76"),
            "Every member takes the ceiling share, and all members are equal"
        );
    }

    let members_total: BigDecimal = shares.iter().sum();
    assert_eq!(members_total, dec("495.04"));

    let payer_share = dec("618.79") - &members_total;
    assert_eq!(
        payer_share,
        dec("123.75"),
        "The payer keeps the remainder, which is the SMALLEST share"
    );
    assert!(
        payer_share < shares[0],
        "The direction is the point: payer {} must be below a member share {}",
        payer_share,
        shares[0]
    );
    assert_eq!(
        &shares[0] - &payer_share,
        dec("0.01"),
        "And the gap is a single penny on this total"
    );
}

/// The backend generator and the frontend "Split equally" button now agree.
///
/// They disagreed in the first version of this feature, which is how the wrong
/// direction survived review: each side looked right on its own. `equalSplits`
/// (`frontend/src/features/transactions/lib/ledger.ts`) keeps the floor for the payer
/// and hands the spare pennies to the others; these are the values it produces.
#[tokio::test]
async fn test_generator_agrees_with_the_frontend_split_equally_button() {
    // equalSplits(17.43, 1) -> others ["8.72"], payer 8.71.
    let shares = equal_member_shares(&dec("17.43"), 1);
    assert_eq!(shares, vec![dec("8.72")]);
    assert_eq!(dec("17.43") - &shares[0], dec("8.71"));

    // equalSplits(618.79, 4) -> others ["123.76" x4], payer 123.75.
    let shares = equal_member_shares(&dec("618.79"), 4);
    let members_total: BigDecimal = shares.iter().sum();
    assert!(shares.iter().all(|s| s == &dec("123.76")));
    assert_eq!(dec("618.79") - members_total, dec("123.75"));

    // An exact division leaves everyone equal.
    let shares = equal_member_shares(&dec("100.00"), 4);
    let members_total: BigDecimal = shares.iter().sum();
    assert!(shares.iter().all(|s| s == &dec("20.00")));
    assert_eq!(dec("100.00") - members_total, dec("20.00"));
}

/// A group with NO provider mapping pushes normally, ungrouped.
///
/// A group is useful purely as a way to pre-fill split rows. That must not fail, and
/// it must not invent a group id.
#[tokio::test]
async fn test_group_without_a_provider_mapping_pushes_ungrouped() {
    let fx = setup_group_fixture(GroupFixtureOptions {
        map_group: false,
        ..Default::default()
    });

    let transaction = fx.add_group_transaction("Unmapped group", "-60.00", "2026-12-01T12:00:00Z");
    let result = fx
        .service
        .send_split(transaction)
        .await
        .expect("An unmapped group must still sync");

    assert_eq!(result["status"], "created");
    assert_eq!(
        fx.stub.created_group_ids(),
        vec![None],
        "With no mapping the expense must be pushed with NO group id"
    );
}

/// A group with NO provider mapping behaves exactly like a free-form split, and since
/// #106 that means an unmapped member's row REFUSES the push rather than pushing an
/// expense without them.
///
/// History: the member-mapping check used to run BEFORE the group-mapping check, so a
/// convenience-only group refused while the same people with no group label pushed.
/// That inconsistency was fixed by making the group push like free-form. #106 then made
/// free-form refuse a silently dropped share, and the group label still must not change
/// the outcome either way, so this now pins the refusal.
#[tokio::test]
async fn test_unmapped_group_with_an_unmapped_member_refuses_like_free_form() {
    let fx = setup_group_fixture(GroupFixtureOptions {
        map_group: false,
        unmapped_members: vec![2],
        ..Default::default()
    });

    let transaction =
        fx.add_group_transaction("Convenience group", "-100.00", "2026-12-01T12:00:00Z");
    let error = fx
        .service
        .send_split(transaction)
        .await
        .expect_err("An unmapped member's share must not be dropped from the push");

    assert!(
        error
            .to_string()
            .contains("Group Member 3 has no Splitwise mapping"),
        "The refusal must name the unmapped member, got: {}",
        error
    );
    assert_eq!(fx.stub.created_count(), 0, "Nothing may be pushed");
}

/// Clearing the split group moves the expense OUT of the provider group (#111).
///
/// The owner ruled on 2026-12-09 (PRINCIPLES.md principle 1): "Moving a transaction out
/// of a group moves the expense out of that group." This used to pin the opposite, as a
/// flagged decision. The clear goes through the real `update_transaction` and the
/// re-push through `sync_on_update`, exactly as the PUT handler runs them.
#[tokio::test]
async fn test_clearing_the_group_moves_the_expense_out_of_the_provider_group() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let transaction = fx.add_group_transaction("Thai massage", "-100.00", "2026-12-01T12:00:00Z");
    fx.service
        .send_split(transaction)
        .await
        .expect("Initial sync should succeed");
    assert_eq!(fx.stub.created_group_ids(), vec![Some(103_140_176_i64)]);
    for record in sync_records(&fx, transaction) {
        assert_eq!(
            record.external_group_id.as_deref(),
            Some(EXTERNAL_GROUP_ID),
            "The push must remember which provider group it filed the expense in"
        );
    }

    let request: master_of_coin_backend::models::UpdateTransactionRequest =
        serde_json::from_value(json!({ "split_group_id": null })).expect("request");
    transaction_service::update_transaction(&fx.pool, transaction, fx.user_id, request)
        .await
        .expect("Clearing the group must succeed");
    assert_eq!(stored_split_group_id(&fx.pool, transaction), None);
    fx.service
        .sync_on_update(transaction)
        .await
        .expect("Re-push should succeed");

    assert_eq!(fx.stub.updated_group_ids(), vec![None]);
    assert_eq!(
        fx.stub.updated_removals(),
        vec![true],
        "The update must move the expense out of the group (Splitwise: group_id=0)"
    );
    assert_eq!(
        fx.stub.created_count(),
        1,
        "And clearing a label must not create a second expense"
    );
    for record in sync_records(&fx, transaction) {
        assert_eq!(
            record.external_group_id, None,
            "Once out of the group, the records must say so"
        );
    }

    // A second edit has nothing left to move: the expense is already ungrouped.
    fx.service.sync_on_update(transaction).await.unwrap();
    assert_eq!(fx.stub.updated_removals(), vec![true, false]);
}

/// An expense MOC never put in a group is never pulled out of one.
///
/// It may have been grouped by hand on Splitwise; an ungrouped transaction is not a
/// statement that the expense belongs nowhere. So an edit omits `group_id` entirely.
#[tokio::test]
async fn test_an_expense_moc_never_grouped_is_left_in_its_provider_group() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let transaction = fx.add_transaction_with_group(
        "Never grouped",
        "-30.00",
        "2026-12-01T12:00:00Z",
        None,
        &fx.person_ids[..1],
    );
    fx.service.send_split(transaction).await.unwrap();
    assert_eq!(fx.stub.created_group_ids(), vec![None]);

    fx.service.sync_on_update(transaction).await.unwrap();
    assert_eq!(fx.stub.updated_group_ids(), vec![None]);
    assert_eq!(
        fx.stub.updated_removals(),
        vec![false],
        "An expense pushed with no group must never be moved out of one"
    );
}

/// Records written before the provider group was remembered (NULL) behave as before:
/// a grouped transaction re-pushes INTO its group, and that push is what records it.
#[tokio::test]
async fn test_a_record_from_before_the_group_was_remembered_learns_it_on_the_next_push() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let transaction = fx.add_group_transaction("Legacy", "-80.00", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    {
        // What every row in production looks like before this change.
        use master_of_coin_backend::schema::split_sync_records;
        let mut conn = fx.pool.get().unwrap();
        diesel::update(split_sync_records::table)
            .filter(split_sync_records::split_provider_id.eq(fx.provider_id))
            .set(split_sync_records::external_group_id.eq(None::<String>))
            .execute(&mut conn)
            .unwrap();
    }

    fx.service.sync_on_update(transaction).await.unwrap();
    assert_eq!(fx.stub.updated_group_ids(), vec![Some(103_140_176_i64)]);
    assert_eq!(fx.stub.updated_removals(), vec![false]);
    for record in sync_records(&fx, transaction) {
        assert_eq!(record.external_group_id.as_deref(), Some(EXTERNAL_GROUP_ID));
    }
}

/// Validation keys off the rows BEING PUSHED, not the group's current membership.
///
/// It used to check the group's members, which was wrong in both directions:
///
/// - A person removed from the group but still holding a split row was pushed as a
///   participant **without** ever being checked against the provider group. Membership
///   edits deliberately leave history alone, so that became the normal state after any
///   membership change.
/// - A group member with NO row on this transaction could block the push, so adding an
///   unmapped person to a group broke syncing for every past transaction labelled with
///   it, naming someone who was never on it.
#[tokio::test]
async fn test_validation_follows_the_pushed_rows_not_group_membership() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let transaction =
        fx.add_group_transaction("Membership drift", "-100.00", "2026-12-01T12:00:00Z");

    // Direction 1: a group member with NO row on this transaction must not block it.
    // Add an unmapped person to the group; the transaction's four rows are untouched.
    let stranger = {
        let mut conn = fx.pool.get().expect("Failed to get DB connection");
        let person = PersonFactory::new(fx.user_id)
            .name("Never On This Transaction")
            .build(&mut conn);
        diesel::insert_into(split_group_members::table)
            .values(&NewSplitGroupMember {
                split_group_id: fx.group_id,
                person_id: person.id,
            })
            .execute(&mut conn)
            .expect("Failed to add member");
        person.id
    };

    let result = fx
        .service
        .send_split(transaction)
        .await
        .expect("A group member with no row on this transaction must not block the push");
    assert_eq!(result["status"], "created");
    assert_eq!(fx.stub.created_group_ids(), vec![Some(103_140_176_i64)]);

    let created = fx.stub.created();
    let pushed = created.first().expect("One expense");
    assert_eq!(
        pushed.users.len(),
        5,
        "Only the four rows plus the payer are billed; the group's fifth member has no \
         row and must not appear"
    );
    let _ = stranger;

    // Direction 2: a row whose person is NOT mapped to this provider must REFUSE,
    // because `group_splits_by_provider` would silently drop it and roll their share
    // onto the payer. Use a second transaction with an extra, unmapped person.
    let unmapped_person = {
        let mut conn = fx.pool.get().expect("Failed to get DB connection");
        PersonFactory::new(fx.user_id)
            .name("Unmapped Row Holder")
            .build(&mut conn)
            .id
    };
    let mut people = fx.person_ids.clone();
    people.push(unmapped_person);
    let second = fx.add_transaction_with_group(
        "Unmapped row",
        "-100.00",
        "2026-12-02T12:00:00Z",
        Some(fx.group_id),
        &people,
    );

    let error = fx
        .service
        .send_split(second)
        .await
        .expect_err("A row that would be silently dropped must refuse the push");
    let message = error.to_string();
    assert!(
        message.contains("Unmapped Row Holder"),
        "The error must name the person whose share would vanish, got: {}",
        message
    );
    assert!(
        message.contains("no Splitwise mapping"),
        "and say what is actually wrong, got: {}",
        message
    );
    // The remedy must not be destructive. An earlier wording said "map them to this
    // provider" for everyone absent from the push, including people already mapped to
    // the OTHER provider — and since `person_split_configs` is UNIQUE(person_id), the
    // only way to obey that was to destroy the mapping they had. The two cases now get
    // different messages, and this one is the genuinely-unmapped person.
    assert!(
        !message.contains("Map them to this provider"),
        "The advice must not be the destructive one, got: {}",
        message
    );
    assert_eq!(
        fx.stub.created_count(),
        1,
        "Only the first transaction pushed; the second must not have"
    );
}

/// A group split on a GBP account produces a GBP expense.
///
/// `currency_code` comes from the ACCOUNT (`split_sync_service.rs:353`), and the first
/// cross-currency split went in on 2026-12-05. Group support must not reroute that.
#[tokio::test]
async fn test_group_split_on_a_gbp_account_pushes_gbp() {
    let fx = setup_group_fixture(GroupFixtureOptions {
        currency: CurrencyCode::Gbp,
        ..Default::default()
    });

    let transaction = fx.add_group_transaction("London dinner", "-80.00", "2026-12-01T12:00:00Z");
    fx.service
        .send_split(transaction)
        .await
        .expect("Sync should succeed");

    let created = fx.stub.created();
    let pushed = created.first().expect("One expense should be pushed");
    assert_eq!(
        pushed.currency_code, "GBP",
        "The currency must come from the account, not a default"
    );
    assert_eq!(
        pushed.group_id,
        Some(103_140_176_i64),
        "A cross-currency split must still land in the mapped group"
    );
}

// ============================================================================
// The v1.0.5 collision fix, with a group id in play
// ============================================================================

/// Two same-total group transactions each get their OWN expense.
///
/// The v1.0.5 fix (`find_expense_ids_linked_to_other_transactions`) must keep working
/// with a group id present: adding `group_id` to the create path must not change the
/// matching predicate. The regression it guards cost EUR 31.31 across 5 collisions.
#[tokio::test]
async fn test_collision_fix_still_holds_for_group_transactions() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let first = fx.add_group_transaction("KLIA Ekspres", "-39.20", "2026-10-03T12:00:00Z");
    let first_result = fx
        .service
        .send_split(first)
        .await
        .expect("First sync should succeed");
    assert_eq!(first_result["status"], "created");

    let second = fx.add_group_transaction("KLIA Ekspres", "-39.20", "2026-10-04T12:00:00Z");
    let second_result = fx
        .service
        .send_split(second)
        .await
        .expect("Second sync should succeed");

    assert_eq!(
        second_result["status"], "created",
        "A second same-total group transaction must create its own expense"
    );
    assert_eq!(fx.stub.created_count(), 2);

    let first_id = fx.linked_expense_id(first).expect("First should be linked");
    let second_id = fx
        .linked_expense_id(second)
        .expect("Second should be linked");
    assert_ne!(
        first_id, second_id,
        "Two transactions must never share one external expense, group or not"
    );

    assert_eq!(
        fx.stub.created_group_ids(),
        vec![Some(103_140_176_i64), Some(103_140_176_i64)],
        "Both expenses belong in the group; distinctness must not come from dropping it"
    );
}

/// A transaction still sees its OWN linked expense as a candidate when a group is set.
///
/// Guards the over-blunt version of the collision fix: excluding every expense with
/// any sync record would also hide a transaction's own expense and break re-sync
/// after an edit, which matters more now that the group makes edits re-push.
#[tokio::test]
async fn test_group_transaction_still_matches_its_own_expense() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let transaction = fx.add_group_transaction("Uno Pizza", "-68.00", "2026-10-03T12:00:00Z");
    fx.service
        .send_split(transaction)
        .await
        .expect("Sync should succeed");
    let own_expense_id = fx
        .linked_expense_id(transaction)
        .expect("Should be linked after sync");

    let candidates = fx
        .service
        .find_split_match(transaction)
        .await
        .expect("Matching should succeed");

    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.external_expense_id == own_expense_id),
        "A group transaction must still see its own expense as a candidate"
    );
}

// ============================================================================
// Update path: the same expense is updated, and the group survives the edit
// ============================================================================

/// Editing an already-synced group transaction updates the SAME expense and keeps the
/// group, rather than creating a second one or silently un-grouping it.
///
/// `UpdateExternalExpense` had no `group_id` field at all, and SplitPro's
/// `update_expense` sent `"groupId": null` unconditionally. Since the update handler
/// re-pushes on every PUT, a grouped expense was one edit away from being moved out of
/// its group.
#[tokio::test]
async fn test_editing_a_synced_group_transaction_keeps_the_group_on_the_same_expense() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let transaction = fx.add_group_transaction("Thai massage", "-100.00", "2026-12-01T12:00:00Z");
    fx.service
        .send_split(transaction)
        .await
        .expect("Initial sync should succeed");
    let expense_id = fx
        .linked_expense_id(transaction)
        .expect("Should be linked after the first sync");
    assert_eq!(fx.stub.created_count(), 1);

    // Re-push the way `PUT /transactions/:id` does.
    fx.service
        .sync_on_update(transaction)
        .await
        .expect("Re-push should succeed");

    assert_eq!(
        fx.stub.created_count(),
        1,
        "An edit must UPDATE the existing expense, never create a second one"
    );
    assert_eq!(
        fx.stub.updated_expense_ids(),
        vec![expense_id.clone()],
        "The update must target the expense this transaction already owns"
    );
    assert_eq!(
        fx.stub.updated_group_ids(),
        vec![Some(103_140_176_i64)],
        "The edit must carry the group id, or the expense is moved out of its group"
    );
    assert_eq!(
        fx.linked_expense_id(transaction),
        Some(expense_id),
        "The link must not move"
    );
}

/// Switching to a group that shares NO members keeps the same remote expense.
///
/// This is the regression the first version of this feature shipped with, and the
/// reason the earlier test was not coverage: that test used two groups overlapping on
/// one person, so one split row always survived carrying the sync record, and it
/// passed for an incidental reason.
///
/// With DISJOINT groups every original row is deleted. Because
/// `split_sync_records.transaction_split_id` is `ON DELETE CASCADE`, that used to
/// destroy the only pointer to the remote expense: the expense stayed upstream still
/// billing the old people, and the re-push created a SECOND one. Exactly the defect
/// class the v1.0.5 collision fix exists to prevent.
#[tokio::test]
async fn test_switching_to_a_disjoint_group_keeps_the_same_expense() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let transaction = fx.add_group_transaction("Thai massage", "-100.00", "2026-12-01T12:00:00Z");
    fx.service
        .send_split(transaction)
        .await
        .expect("Initial sync should succeed");
    let expense_id = fx
        .linked_expense_id(transaction)
        .expect("Should be linked after the first sync");
    assert_eq!(fx.stub.created_count(), 1);

    // A second group with four entirely different people. No overlap at all.
    let (other_group, other_members) = fx.add_disjoint_group(4);
    for person in &other_members {
        assert!(
            !fx.person_ids.contains(person),
            "The groups must be disjoint for this test to mean anything"
        );
    }

    // ⛔ The splits are sent explicitly now. The subject is unchanged: every existing row is
    // replaced by rows for four entirely different people, and the sync record must carry
    // forward or the remote expense is orphaned. Only the ROUTE to that state changed -- the
    // server used to derive these four rows itself from the group.
    //
    // -100.00 across four members plus the payer is 20.00 each, exactly.
    let replacement: Vec<(Uuid, &str)> = other_members.iter().map(|p| (*p, "20.00")).collect();
    fx.switch_group_with_splits(transaction, other_group, &replacement)
        .await
        .expect("Switching to a disjoint group should succeed");

    // The pointer must have survived the wholesale row replacement.
    assert_eq!(
        fx.linked_expense_id(transaction).as_deref(),
        Some(expense_id.as_str()),
        "The link to the remote expense must survive a disjoint group switch; losing \
         it orphans the expense upstream"
    );

    fx.service
        .sync_on_update(transaction)
        .await
        .expect("Re-push after the switch should succeed");

    assert_eq!(
        fx.stub.created_count(),
        1,
        "A group switch must UPDATE the existing expense, never create a second one"
    );
    assert_eq!(
        fx.stub.updated_expense_ids(),
        vec![expense_id.clone()],
        "The update must target the expense this transaction already owned"
    );

    // And the expense now bills the NEW people, not the old ones.
    let expenses = fx.stub.expenses();
    let expense = expenses
        .iter()
        .find(|e| e.external_expense_id == expense_id)
        .expect("The expense should still exist");
    for old_external in &fx.member_external_ids {
        assert!(
            !expense
                .users
                .iter()
                .any(|user| &user.external_user_id == old_external),
            "The old group's members must no longer be billed on this expense"
        );
    }
    assert_eq!(expense.users.len(), 5, "Four new members plus the payer");

    // The new members ARE billed on it.
    let expense_user_ids: Vec<&str> = expense
        .users
        .iter()
        .map(|user| user.external_user_id.as_str())
        .collect();
    for person_id in &other_members {
        let external = {
            let mut conn = fx.pool.get().expect("Failed to get DB connection");
            person_split_configs::table
                .filter(person_split_configs::person_id.eq(person_id))
                .select(person_split_configs::external_user_id)
                .first::<String>(&mut conn)
                .expect("New member should be mapped")
        };
        assert!(
            expense_user_ids.contains(&external.as_str()),
            "New member {} must be billed on the carried-forward expense",
            external
        );
    }

    // Exactly ONE expense belongs to this transaction.
    let records = SplitSyncRecordRepository::find_by_transaction_id(&fx.pool, transaction)
        .expect("Failed to load sync records");
    let distinct: std::collections::HashSet<String> = records
        .iter()
        .filter_map(|record| record.external_expense_id.clone())
        .collect();
    assert_eq!(
        distinct.len(),
        1,
        "The transaction must own exactly one expense after the switch, found {:?}",
        distinct
    );

    // And the v1.0.5 predicate must still regard that expense as THIS transaction's,
    // which is what makes carrying it forward legitimate: the guard excludes expenses
    // claimed by ANOTHER transaction, never a transaction's own.
    let claimed_by_others =
        SplitSyncRecordRepository::find_expense_ids_linked_to_other_transactions(
            &fx.pool,
            transaction,
            fx.provider_id,
        )
        .expect("Predicate should run");
    assert!(
        !claimed_by_others.contains(&expense_id),
        "A transaction's own carried-forward expense must never look like another \
         transaction's claim"
    );
}

/// When a surviving row and a departing row point at DIFFERENT expenses on the same
/// provider, the edit is refused rather than orphaning one of them.
///
/// The carry-forward logic skipped this case: its ambiguity check is built only from
/// the DEPARTING rows, so it saw one expense and found nothing to disagree with, and
/// the "is it already linked?" test was a bare boolean, so a surviving row holding a
/// different expense counted as "already handled". The departing row was then deleted,
/// its sync record cascaded, and its expense was orphaned silently with a 200.
///
/// Not reachable from today's data (no transaction currently has splits pointing at
/// two expenses on one provider), which is exactly why it needs a test: "not currently
/// in the data" is how the first orphan class survived.
#[tokio::test]
async fn test_two_expenses_on_one_provider_refuses_rather_than_orphaning_one() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let transaction = fx.add_group_transaction("Two expenses", "-100.00", "2026-12-01T12:00:00Z");

    // Member 0 is linked to expense X, member 1 to a DIFFERENT expense Y.
    fx.link_split_to_expense(fx.person_ids[0], transaction, "expense-X");
    fx.link_split_to_expense(fx.person_ids[1], transaction, "expense-Y");

    // Switch to a group holding only member 0: member 0 survives (holding X) and
    // member 1 departs (holding Y, which would lose its only anchor).
    // ⛔ REWRITTEN, NOT DELETED: the trigger changed, the hazard did not.
    //
    // This used to send the group alone and let the server derive one row, dropping the other
    // three. Derivation is gone, so that call no longer drops anything. ⇒ But a client can
    // still drop member 1's row by sending `splits` WITHOUT them -- so the orphaning hazard is
    // reachable exactly as before, by an explicit request rather than an inferred one, and the
    // refusal still has to fire. Deleting this test would have retired a live guard because
    // its old route disappeared.
    let subset = fx.add_group_of(&[fx.person_ids[0]]);
    let error = fx
        .switch_group_with_splits(transaction, subset, &[(fx.person_ids[0], "20.00")])
        .await
        .expect_err("Dropping a row that is the only anchor for a second expense must be refused");

    let message = error.to_string();
    assert!(
        message.contains("expense-X") && message.contains("expense-Y"),
        "The error must name BOTH expenses so the owner can see what is in conflict, got: {}",
        message
    );

    // ---- ASSERT THE VALUE, NEVER THE SHAPE -----------------------------------
    //
    // The first version of this test asserted a row COUNT and "both ids still
    // present", and passed while the refusal committed half an edit: one member's
    // share had already been rewritten from 20.00 to 50.00 and the group label had
    // already changed, leaving 110.00 of splits against a 100.00 expense. A count
    // cannot see a wrong number. So assert the amounts and the stored label.
    let after = stored_splits(&fx.pool, transaction);
    assert_eq!(after.len(), 4, "No row may be added or removed");
    for (_, amount) in &after {
        assert_eq!(
            amount,
            &dec("20.00"),
            "Every share must be EXACTLY as it was before the refused edit"
        );
    }
    let total: BigDecimal = after.iter().map(|(_, amount)| amount.clone()).sum();
    assert_eq!(
        total,
        dec("80.00"),
        "And they must still sum to the pre-edit total, not the re-derived one"
    );
    assert_eq!(
        stored_split_group_id(&fx.pool, transaction),
        Some(fx.group_id),
        "The group label must be rolled back to the ORIGINAL group, not left pointing \
         at the one the refused edit asked for"
    );

    let records = SplitSyncRecordRepository::find_by_transaction_id(&fx.pool, transaction)
        .expect("Failed to load sync records");
    let ids: std::collections::HashSet<String> = records
        .iter()
        .filter_map(|record| record.external_expense_id.clone())
        .collect();
    assert!(
        ids.contains("expense-X") && ids.contains("expense-Y"),
        "A refused edit must leave both expenses linked, found {:?}",
        ids
    );
}

/// Emptying the splits of a SYNCED transaction is allowed again, group or not.
///
/// A refusal was added here and then removed. It had no group condition, so it blocked
/// `splits: []` for every synced transaction in the app — 239 live ones, all free-form —
/// in order to prevent an orphaned expense in a feature that is not even live. Worse,
/// its error message advised "clear the split group first", which does nothing, because
/// the check never looked at the group: the only escape was deleting the transaction.
///
/// Emptying the splits DOES release the remote expense, and that is now handled: the
/// expense is deleted on the provider after the edit commits (#109, see
/// `test_emptying_splits_deletes_the_remote_expense_once_after_the_commit`).
#[tokio::test]
async fn test_emptying_splits_on_a_synced_transaction_is_allowed() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    // A GROUP transaction, synced.
    let grouped = fx.add_group_transaction("Grouped", "-100.00", "2026-12-01T12:00:00Z");
    fx.service
        .send_split(grouped)
        .await
        .expect("Initial sync should succeed");
    assert!(fx.linked_expense_id(grouped).is_some());

    let request: master_of_coin_backend::models::UpdateTransactionRequest =
        serde_json::from_value(json!({ "splits": [] })).expect("request must deserialize");
    master_of_coin_backend::services::transaction_service::update_transaction(
        &fx.pool, grouped, fx.user_id, request,
    )
    .await
    .expect("Emptying the splits of a synced GROUP transaction must be allowed");

    assert!(
        stored_splits(&fx.pool, grouped).is_empty(),
        "The splits must actually be gone"
    );

    // And a FREE-FORM one, which is the 239-transaction case.
    let free_form = fx.add_transaction_with_group(
        "Free form",
        "-40.00",
        "2026-12-02T12:00:00Z",
        None,
        &fx.person_ids[..1],
    );
    fx.service
        .send_split(free_form)
        .await
        .expect("Free-form sync should succeed");
    assert!(fx.linked_expense_id(free_form).is_some());

    let request: master_of_coin_backend::models::UpdateTransactionRequest =
        serde_json::from_value(json!({ "splits": [] })).expect("request must deserialize");
    master_of_coin_backend::services::transaction_service::update_transaction(
        &fx.pool, free_form, fx.user_id, request,
    )
    .await
    .expect("Emptying the splits of a synced FREE-FORM transaction must be allowed");

    assert!(
        stored_splits(&fx.pool, free_form).is_empty(),
        "Free-form behaviour must be exactly what it was before this feature"
    );
}

/// A refusal writes a Failed sync record, so blocking is visible rather than a 200
/// and a log line.
///
/// The validation refuses before the provider call, which is the only place failures
/// are normally recorded, so without explicit bookkeeping a refused push is
/// indistinguishable from a successful one from the outside.
#[tokio::test]
async fn test_a_refused_group_push_records_a_failed_sync_record() {
    let fx = setup_group_fixture(GroupFixtureOptions {
        unmapped_members: vec![2],
        ..Default::default()
    });

    let transaction =
        fx.add_group_transaction("Unmapped member", "-100.00", "2026-12-01T12:00:00Z");
    let error = fx
        .service
        .send_split(transaction)
        .await
        .expect_err("The push must be refused");

    let records = SplitSyncRecordRepository::find_by_transaction_id(&fx.pool, transaction)
        .expect("Failed to load sync records");

    assert!(
        !records.is_empty(),
        "A refusal must leave a sync record; otherwise it is silent"
    );
    assert!(
        records.iter().all(|record| record.sync_status == "failed"),
        "The records must be marked failed, got {:?}",
        records.iter().map(|r| &r.sync_status).collect::<Vec<_>>()
    );
    let reason = records
        .iter()
        .find_map(|record| record.last_error.clone())
        .expect("The reason must be recorded, not just the status");
    assert!(
        reason.contains("Group Member 3"),
        "The recorded reason must name who cannot be pushed, got: {}",
        reason
    );
    assert!(
        error.to_string().contains("Group Member 3"),
        "and the returned error should say the same thing"
    );
    assert_eq!(fx.stub.created_count(), 0, "Nothing may be pushed");
}

/// A re-push sends the identical date string, so an edit cannot shift the calendar day.
///
/// Issue #100 (Splitwise localising an offset-less datetime) is out of scope, but group
/// support makes `update_expense` run on more edits, so the question "does a re-push
/// move the date" has to be answered rather than assumed. Create and update use the
/// same formatter on the same `DateTime<Utc>`, so a re-push is idempotent for dates.
#[tokio::test]
async fn test_re_push_does_not_shift_the_expense_date() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let transaction = fx.add_group_transaction("Date check", "-45.00", "2026-12-01T23:30:00Z");
    fx.service
        .send_split(transaction)
        .await
        .expect("Initial sync should succeed");

    let created = fx.stub.created();
    let pushed_date = created.first().expect("One expense").date;

    fx.service
        .sync_on_update(transaction)
        .await
        .expect("Re-push should succeed");

    let expenses = fx.stub.expenses();
    let stored = expenses
        .first()
        .expect("The stub should still hold the expense");
    assert_eq!(
        stored.date,
        pushed_date.to_rfc3339(),
        "A re-push must send the same instant it created the expense with"
    );
    assert_eq!(
        pushed_date.date_naive().to_string(),
        "2026-12-01",
        "And that instant must still be the transaction's own day"
    );
}

/// Removing a member from a group leaves already-synced transactions untouched.
#[tokio::test]
async fn test_removing_a_group_member_leaves_synced_transactions_alone() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    let transaction = fx.add_group_transaction("Thai massage", "-100.00", "2026-12-01T12:00:00Z");
    fx.service
        .send_split(transaction)
        .await
        .expect("Sync should succeed");

    let splits_before = stored_splits(&fx.pool, transaction);
    let ids_before = stored_split_ids(&fx.pool, transaction);
    assert_eq!(splits_before.len(), 4);

    fx.remove_member(fx.person_ids[3]);

    let splits_after = stored_splits(&fx.pool, transaction);
    assert_eq!(
        splits_before, splits_after,
        "Editing group membership must not rewrite history"
    );
    assert_eq!(
        ids_before,
        stored_split_ids(&fx.pool, transaction),
        "Split row identity must survive, or the sync records hanging off it are orphaned"
    );
    assert!(
        fx.linked_expense_id(transaction).is_some(),
        "The expense link must survive a membership edit"
    );
}

// ============================================================================
// Update path through the API: assert the STORED value, not the response
// ============================================================================

/// Set up a user with two groups and return everything an API-level test needs.
struct ApiGroupCtx {
    server: axum_test::TestServer,
    token: String,
    pool: DbPool,
    account_id: Uuid,
    category_id: Uuid,
    group_a: Uuid,
    group_b: Uuid,
    person_ids: Vec<Uuid>,
    _cleanup: UserCleanup,
}

async fn setup_api_group_ctx(label: &str) -> ApiGroupCtx {
    let server = create_test_server().await;
    let pool = get_test_db_pool();
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();

    let auth = register_test_user(
        &server,
        &format!("sg_{}_{}", label, timestamp),
        &format!("sg_{}_{}@example.com", label, timestamp),
        "SecurePass123!",
        "Split Group User",
    )
    .await;

    let account = create_test_account(&server, &auth.token, "Group Account").await;
    let category = create_test_category(&server, &auth.token, "Group Category").await;

    let mut person_ids = Vec::new();
    for index in 0..4 {
        let person =
            create_test_person(&server, &auth.token, &format!("Member {}", index + 1)).await;
        person_ids.push(person.id);
    }

    // Group A holds the first three people, group B the last two, so they overlap on
    // one person: that overlap is what proves an upsert preserved a row rather than
    // deleting and recreating it.
    let group_a: serde_json::Value = extract_json(
        post_authenticated(
            &server,
            "/api/v1/split-groups",
            &auth.token,
            &json!({"name": "Group A", "person_ids": [person_ids[0], person_ids[1], person_ids[2]]}),
        )
        .await,
    );
    let group_b: serde_json::Value = extract_json(
        post_authenticated(
            &server,
            "/api/v1/split-groups",
            &auth.token,
            &json!({"name": "Group B", "person_ids": [person_ids[2], person_ids[3]]}),
        )
        .await,
    );

    ApiGroupCtx {
        server,
        token: auth.token,
        pool: pool.clone(),
        account_id: account.id,
        category_id: category.id,
        group_a: Uuid::parse_str(group_a["id"].as_str().unwrap()).unwrap(),
        group_b: Uuid::parse_str(group_b["id"].as_str().unwrap()).unwrap(),
        person_ids,
        _cleanup: UserCleanup {
            pool,
            user_id: auth.user.id,
        },
    }
}

/// A PUT that sets, changes, and clears `split_group_id` moves the STORED value each
/// time.
///
/// This catches the most likely way this feature ships broken. `UpdateTransactionRequest` carries no
/// `#[serde(deny_unknown_fields)]` — deliberately, since the frontend posts
/// create-shaped bodies to the update endpoint — so if `split_group_id` were missing
/// from that struct the PUT would return 200 and silently discard it. There are two
/// further silent-drop sites behind that one, neither caught by the compiler: the
/// hand-written `UpdateTransaction { .. }` literal in `transaction_service`, and the
/// per-field `if let Some(..)` UPDATE arms in `repositories::transaction`.
#[tokio::test]
async fn test_put_sets_changes_and_clears_the_stored_split_group() {
    let ctx = setup_api_group_ctx("setclear").await;

    // Create unsplit, with no group.
    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Group label round trip",
                "amount": -90.00,
                "date": "2026-12-01T12:00:00Z",
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        None,
        "A transaction created without a group must have none"
    );

    // SET.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"split_group_id": ctx.group_a}),
    )
    .await;
    assert_status(&response, 200);
    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        Some(ctx.group_a),
        "Setting the group must change the STORED value, not just the response"
    );

    // Setting a group on an unsplit transaction derives the shares.
    // ⛔ ZERO, NOT THREE. Setting a group no longer invents split rows.
    //
    // This asserted 3 -- "Group A has three members, so three rows are derived" -- until the
    // 2026-12-12 ruling deleted the derivation arms. `split_group_id` is a LABEL recording
    // WHICH group was used; it is not an instruction to compute. ⇒ So "a group and no splits"
    // is now a legitimate state rather than a half-written one, and that is worth asserting
    // positively rather than leaving as the absence of the old assertion.
    assert_eq!(
        stored_splits(&ctx.pool, transaction_id).len(),
        0,
        "setting a group must record the label and invent NO splits"
    );

    // CHANGE. Switching the label is just another label write now -- there are no rows to
    // re-derive and none to protect, so neither the old re-derivation nor the refusal that
    // guarded it applies.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"split_group_id": ctx.group_b}),
    )
    .await;
    assert_status(&response, 200);
    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        Some(ctx.group_b),
        "Changing the group must move the stored value"
    );
    // ⛔ STILL ZERO. The rows do NOT follow the group, because nothing derives them.
    //
    // This asserted 2 ("Group B has two members, so the rows must follow the new group") and
    // then checked they were B's members. Both encoded the derivation the 2026-12-12 ruling
    // deleted. ⇒ I fixed the SET step of this test and missed this one, which is the same
    // assumption twice in one function -- so the test went from "0 vs 3" to "0 vs 2" and
    // failed again on the second run.
    //
    // ⇒ The label moves, the rows do not. Row-following-the-group is now something a client
    // asks for by sending `splits`; the tests that exercise that live under the provider
    // fixtures and use `switch_group_with_splits`.
    let after_switch = stored_splits(&ctx.pool, transaction_id);
    assert!(
        after_switch.is_empty(),
        "changing the group label must not invent or move split rows, found {:?}",
        after_switch
    );

    // An unrelated PUT must leave it alone: absent means "do not change".
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"title": "Renamed, group untouched"}),
    )
    .await;
    assert_status(&response, 200);
    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        Some(ctx.group_b),
        "A PUT that does not mention the group must not clear it"
    );

    // CLEAR with an explicit null.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"split_group_id": null}),
    )
    .await;
    assert_status(&response, 200);
    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        None,
        "An explicit null must CLEAR the group; this is why the field is a double-Option"
    );
}

// ⛔ SIX TESTS WERE DELETED HERE ON 2026-12-12, NOT FIXED. Recorded so the deletion is a
// decision a reader can audit rather than a gap they discover.
//
// The owner ruled that the frontend calculates splits and the backend validates them, so
// the server's derivation arm `(None, Some(member_ids))` is gone. These six asserted
// behaviour that no longer exists:
//
//   test_create_with_a_group_derives_equal_shares
//   test_changing_the_amount_re_derives_shares_that_sum_exactly
//   test_amount_only_edit_derives_across_row_holders_not_current_members
//   test_assigning_an_empty_group_is_refused_and_changes_nothing   (the refusal was on that arm)
//   test_preview_is_owner_scoped_and_writes_nothing                (endpoint deleted)
//   test_preview_matches_what_a_save_actually_stores               (endpoint deleted)
//
// ⇒ Their coverage is REPLACED, not dropped: `test_split_vector.rs` asserts the share rule's
// numbers against the shared fixture that the TypeScript suite reads from the same file.
//
// ⛔ It does NOT read the database -- that file has no pool and no server. This comment, and
// `test_split_vector.rs`'s own header, both claimed it "asserts what the database returns
// after a write". The DB round-trip lives in THIS file
// (`test_the_stored_rows_match_the_shared_vector`), which is a different test in a different
// module, and attributing it to the vector file overstated what one file proves.
//
// Keeping them would have meant keeping assertions about a deleted code path, which is how
// a suite stays green and stops meaning anything.

/// Explicit splits beat the group's equal shares, which is what "editable afterwards"
/// means.
#[tokio::test]
async fn test_explicit_splits_win_over_group_derivation() {
    let ctx = setup_api_group_ctx("explicit").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Hand-tuned group split",
                "amount": -100.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 10.00},
                    {"person_id": ctx.person_ids[1], "amount": 20.00},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    let splits = stored_splits(&ctx.pool, transaction_id);
    assert_eq!(
        splits.len(),
        2,
        "The explicit list must be honoured verbatim"
    );
    assert_eq!(splits[0].1, dec("10.00"));
    assert_eq!(splits[1].1, dec("20.00"));
    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        Some(ctx.group_a),
        "The group label still records how the split was made"
    );
}

// ⛔ test_assigning_a_group_over_existing_free_form_splits_is_refused WAS HERE.
//
// Deleted 2026-12-12 along with the refusal it tested. That refusal existed because assigning
// a group to a transaction holding free-form splits made the server RE-DERIVE them, silently
// overwriting hand-set amounts. The owner ruled that the frontend calculates, so nothing
// re-derives and omitting `splits` leaves the rows alone.
//
// ⇒ The PROPERTY is gone, not merely re-routed: there is no silent overwrite left to refuse.
// A test asserting a 422 here would pin behaviour the ruling removed.

/// A split for someone outside the group is refused, naming them.
#[tokio::test]
async fn test_split_with_a_non_member_is_refused_while_a_group_is_set() {
    let ctx = setup_api_group_ctx("stranger").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Group plus a stranger",
                "amount": -60.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    // person_ids[3] is in group B only.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({
            "splits": [{"person_id": ctx.person_ids[3], "amount": 15.00}],
        }),
    )
    .await;

    assert_eq!(
        response.status_code().as_u16(),
        422,
        "A split for a non-member must be refused, body: {:?}",
        response.text()
    );
    let body = response.text();
    assert!(
        body.contains("Member 4"),
        "The error must name the person, got: {}",
        body
    );
}

/// Group A to group B: shared members keep their row IDENTITY, departed members are
/// removed, new members are added.
///
/// Row identity is the point. `split_sync_records.transaction_split_id` cascades on
/// delete, so a delete-and-recreate would discard the sync record and leave the
/// upstream expense claimed by nothing. That is the shape of the bug that lost
/// EUR 31.31 and became the v1.0.5 fix.
#[tokio::test]
async fn test_switching_groups_upserts_shared_members_and_removes_departed_ones() {
    let ctx = setup_api_group_ctx("switch").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Switching groups",
                "amount": -120.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                // ⛔ THE CLIENT SENDS THE SHARES. The server does not derive them.
                //
                // This test used to post `split_group_id` alone and assert three rows
                // appeared. The owner ruled on 2026-12-12 that the frontend calculates, so
                // the derivation arm is gone and that create stored ZERO splits -- which is
                // how this test failed with `left: 0, right: 3`.
                //
                // ⇒ The SUBJECT here is row identity across a group switch, not the
                // arithmetic. 120.00 over four ways (three members plus the payer) is 30.00
                // each, which is what the client would compute and send.
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 30.00},
                    {"person_id": ctx.person_ids[1], "amount": 30.00},
                    {"person_id": ctx.person_ids[2], "amount": 30.00},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    let splits_a = stored_splits(&ctx.pool, transaction_id);
    assert_eq!(splits_a.len(), 3, "Group A has three members");
    assert_eq!(
        splits_a
            .iter()
            .map(|(_, amount)| master_of_coin_backend::utils::decimal::money_string(amount))
            .collect::<Vec<_>>(),
        vec!["30.00", "30.00", "30.00"],
        "stored AS SENT -- the server must not have recomputed these"
    );

    // The row id of the person who is in BOTH groups.
    let shared_person = ctx.person_ids[2];
    let shared_row_id_before = {
        let mut conn = ctx.pool.get().unwrap();
        transaction_splits::table
            .filter(transaction_splits::transaction_id.eq(transaction_id))
            .filter(transaction_splits::person_id.eq(shared_person))
            .select(transaction_splits::id)
            .first::<Uuid>(&mut conn)
            .expect("Shared member should have a split row")
    };

    // Switch to group B, saying explicitly what the splits become.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({
            "split_group_id": ctx.group_b,
            "splits": [
                {"person_id": ctx.person_ids[2], "amount": 40.00},
                {"person_id": ctx.person_ids[3], "amount": 40.00},
            ],
        }),
    )
    .await;
    assert_status(&response, 200);

    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        Some(ctx.group_b)
    );

    let splits_b = stored_splits(&ctx.pool, transaction_id);
    assert_eq!(splits_b.len(), 2, "Group B has two members");

    let people_after: Vec<Uuid> = splits_b.iter().map(|(person, _)| *person).collect();
    assert!(
        people_after.contains(&ctx.person_ids[2]) && people_after.contains(&ctx.person_ids[3]),
        "Both group B members must have a row"
    );
    assert!(
        !people_after.contains(&ctx.person_ids[0]) && !people_after.contains(&ctx.person_ids[1]),
        "People only in group A must be gone"
    );

    let shared_row_id_after = {
        let mut conn = ctx.pool.get().unwrap();
        transaction_splits::table
            .filter(transaction_splits::transaction_id.eq(transaction_id))
            .filter(transaction_splits::person_id.eq(shared_person))
            .select(transaction_splits::id)
            .first::<Uuid>(&mut conn)
            .expect("Shared member should still have a split row")
    };
    assert_eq!(
        shared_row_id_before, shared_row_id_after,
        "A member in both groups must keep the SAME split row, so its sync record survives"
    );
}

/// Clearing the group leaves the split rows exactly as they were.
///
/// They are ordinary rows. Deleting them would be silent data loss, and would also
/// cascade away their sync records, orphaning the upstream expense.
#[tokio::test]
async fn test_clearing_the_group_leaves_the_splits_untouched() {
    let ctx = setup_api_group_ctx("clear").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Clearing the group",
                "amount": -90.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                // ⛔ THE CLIENT SENDS THE SHARES -- see the note in
                // test_switching_groups_upserts_shared_members_and_removes_departed_ones.
                // 90.00 over four ways (Group A's three members plus the payer) is 22.50 each.
                // Posting `split_group_id` alone now stores ZERO splits, which is how this test
                // failed with `left: 0, right: 3`; the subject is what happens to the rows
                // AFTERWARDS, so the rows have to exist first.
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 22.50},
                    {"person_id": ctx.person_ids[1], "amount": 22.50},
                    {"person_id": ctx.person_ids[2], "amount": 22.50},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    let splits_before = stored_splits(&ctx.pool, transaction_id);
    let ids_before = stored_split_ids(&ctx.pool, transaction_id);
    assert_eq!(splits_before.len(), 3);
    assert_eq!(
        splits_before
            .iter()
            .map(|(_, amount)| master_of_coin_backend::utils::decimal::money_string(amount))
            .collect::<Vec<_>>(),
        vec!["22.50", "22.50", "22.50"],
        "stored AS SENT -- the server must not have recomputed these"
    );

    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"split_group_id": null}),
    )
    .await;
    assert_status(&response, 200);

    assert_eq!(stored_split_group_id(&ctx.pool, transaction_id), None);
    assert_eq!(
        stored_splits(&ctx.pool, transaction_id),
        splits_before,
        "Clearing the label must not change any share"
    );
    assert_eq!(
        stored_split_ids(&ctx.pool, transaction_id),
        ids_before,
        "Clearing the label must not recreate any row"
    );
}

/// Free-form splits still behave exactly as before when no group is involved.
#[tokio::test]
async fn test_free_form_splits_are_unchanged_without_a_group() {
    let ctx = setup_api_group_ctx("freeform").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Plain free-form split",
                "amount": -50.00,
                "date": "2026-12-01T12:00:00Z",
                "splits": [{"person_id": ctx.person_ids[0], "amount": 17.50}],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        None,
        "A free-form split must carry no group"
    );
    let splits = stored_splits(&ctx.pool, transaction_id);
    assert_eq!(splits.len(), 1);
    assert_eq!(splits[0].1, dec("17.50"));

    // An amount change with no group must NOT re-derive anything.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"amount": -70.00}),
    )
    .await;
    assert_status(&response, 200);

    let splits = stored_splits(&ctx.pool, transaction_id);
    assert_eq!(
        splits[0].1,
        dec("17.50"),
        "Without a group, an amount change must leave free-form shares alone"
    );
}

// ============================================================================
// Group CRUD, ownership, and the deny_unknown_fields guard
// ============================================================================

/// Group CRUD round-trips, and `split_ways` reports members PLUS the owner.
#[tokio::test]
async fn test_group_crud_round_trip() {
    let ctx = setup_api_group_ctx("crud").await;

    let group: serde_json::Value = extract_json(
        get_authenticated(
            &ctx.server,
            &format!("/api/v1/split-groups/{}", ctx.group_a),
            &ctx.token,
        )
        .await,
    );
    assert_eq!(group["name"], "Group A");
    assert_eq!(
        group["split_ways"], 4,
        "Three members plus the owner is a four-way split"
    );
    assert_eq!(group["members"].as_array().unwrap().len(), 3);

    // Rename.
    let renamed: serde_json::Value = extract_json(
        put_authenticated(
            &ctx.server,
            &format!("/api/v1/split-groups/{}", ctx.group_a),
            &ctx.token,
            &json!({"name": "Thai Massaaaaa"}),
        )
        .await,
    );
    assert_eq!(renamed["name"], "Thai Massaaaaa");

    // Replace membership.
    let updated: serde_json::Value = extract_json(
        put_authenticated(
            &ctx.server,
            &format!("/api/v1/split-groups/{}/members", ctx.group_a),
            &ctx.token,
            &json!({"person_ids": [ctx.person_ids[0]]}),
        )
        .await,
    );
    assert_eq!(updated["members"].as_array().unwrap().len(), 1);
    assert_eq!(
        updated["split_ways"], 2,
        "One member plus the owner is a two-way split"
    );

    // List.
    let groups: serde_json::Value =
        extract_json(get_authenticated(&ctx.server, "/api/v1/split-groups", &ctx.token).await);
    assert_eq!(groups.as_array().unwrap().len(), 2);

    // Delete.
    let response = delete_authenticated(
        &ctx.server,
        &format!("/api/v1/split-groups/{}", ctx.group_a),
        &ctx.token,
    )
    .await;
    assert_status(&response, 204);

    let response = get_authenticated(
        &ctx.server,
        &format!("/api/v1/split-groups/{}", ctx.group_a),
        &ctx.token,
    )
    .await;
    assert_status(&response, 404);
}

/// Deleting a group clears the label and leaves the transaction and its splits intact.
///
/// The FK is `ON DELETE SET NULL`. `CASCADE` here would delete TRANSACTIONS, which
/// would be silent destruction of ledger rows.
#[tokio::test]
async fn test_deleting_a_group_keeps_the_transaction_and_its_splits() {
    let ctx = setup_api_group_ctx("groupdel").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Survives group deletion",
                "amount": -90.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                // ⛔ THE CLIENT SENDS THE SHARES -- see the note in
                // test_switching_groups_upserts_shared_members_and_removes_departed_ones.
                // 90.00 over four ways (Group A's three members plus the payer) is 22.50 each.
                // Posting `split_group_id` alone now stores ZERO splits, which is how this test
                // failed with `left: 0, right: 3`; the subject is what happens to the rows
                // AFTERWARDS, so the rows have to exist first.
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 22.50},
                    {"person_id": ctx.person_ids[1], "amount": 22.50},
                    {"person_id": ctx.person_ids[2], "amount": 22.50},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();
    let splits_before = stored_splits(&ctx.pool, transaction_id);
    assert_eq!(splits_before.len(), 3);
    assert_eq!(
        splits_before
            .iter()
            .map(|(_, amount)| master_of_coin_backend::utils::decimal::money_string(amount))
            .collect::<Vec<_>>(),
        vec!["22.50", "22.50", "22.50"],
        "stored AS SENT -- the server must not have recomputed these"
    );

    let response = delete_authenticated(
        &ctx.server,
        &format!("/api/v1/split-groups/{}", ctx.group_a),
        &ctx.token,
    )
    .await;
    assert_status(&response, 204);

    let response = get_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
    )
    .await;
    assert_status(&response, 200);

    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        None,
        "The label must be cleared, not cascade into the transaction"
    );
    assert_eq!(
        stored_splits(&ctx.pool, transaction_id),
        splits_before,
        "Deleting a group must never touch the ledger"
    );
}

/// Removing a member from a group leaves past transactions EDITABLE.
///
/// Regression, and it was two of this feature's own rules colliding: membership edits
/// deliberately leave history alone, so a removed member's split row survives, and the
/// stranger check refused any split naming a non-member. Since the UI resends the
/// preserved rows on every edit, changing just the title returned 422 and named a
/// person the owner had not touched. Nothing could be edited again until they manually
/// deleted the row or cleared the group.
#[tokio::test]
async fn test_removing_a_member_leaves_past_transactions_editable() {
    let ctx = setup_api_group_ctx("editable").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Before the member left",
                "amount": -90.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                // ⛔ THE CLIENT SENDS THE SHARES -- see the note in
                // test_switching_groups_upserts_shared_members_and_removes_departed_ones.
                // 90.00 over four ways (Group A's three members plus the payer) is 22.50 each.
                // Posting `split_group_id` alone now stores ZERO splits, which is how this test
                // failed with `left: 0, right: 3`; the subject is what happens to the rows
                // AFTERWARDS, so the rows have to exist first.
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 22.50},
                    {"person_id": ctx.person_ids[1], "amount": 22.50},
                    {"person_id": ctx.person_ids[2], "amount": 22.50},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();
    let splits_before = stored_splits(&ctx.pool, transaction_id);
    assert_eq!(splits_before.len(), 3);
    assert_eq!(
        splits_before
            .iter()
            .map(|(_, amount)| master_of_coin_backend::utils::decimal::money_string(amount))
            .collect::<Vec<_>>(),
        vec!["22.50", "22.50", "22.50"],
        "stored AS SENT -- the server must not have recomputed these"
    );

    // Drop one member from the group.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/split-groups/{}/members", ctx.group_a),
        &ctx.token,
        &json!({"person_ids": [ctx.person_ids[0], ctx.person_ids[1]]}),
    )
    .await;
    assert_status(&response, 200);

    // The UI resends every preserved row plus the group on any edit. Change only the
    // title.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({
            "title": "Renamed after the member left",
            "split_group_id": ctx.group_a,
            "splits": [
                {"person_id": ctx.person_ids[0], "amount": 22.50},
                {"person_id": ctx.person_ids[1], "amount": 22.50},
                {"person_id": ctx.person_ids[2], "amount": 22.50},
            ],
        }),
    )
    .await;
    assert_eq!(
        response.status_code().as_u16(),
        200,
        "A former member's surviving row must not block editing. Body: {:?}",
        response.text()
    );

    // But a brand-new non-member is still refused: only history is grandfathered.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({
            "splits": [{"person_id": ctx.person_ids[3], "amount": 10.00}],
        }),
    )
    .await;
    assert_eq!(
        response.status_code().as_u16(),
        422,
        "Adding someone who was never on this transaction and is not a member must \
         still be refused. Body: {:?}",
        response.text()
    );
}

/// Create refuses a split for a non-member, matching the update path.
///
/// Create had no such check, so it could STORE a transaction whose splits name someone
/// outside its group, and every later update then refused that stored state with a 422.
#[tokio::test]
async fn test_create_refuses_a_split_for_a_non_member() {
    let ctx = setup_api_group_ctx("createstranger").await;

    // person_ids[3] is in group B only.
    let response = post_authenticated(
        &ctx.server,
        "/api/v1/transactions",
        &ctx.token,
        &json!({
            "account_id": ctx.account_id,
            "category_id": ctx.category_id,
            "title": "Group plus a stranger at create",
            "amount": -60.00,
            "date": "2026-12-01T12:00:00Z",
            "split_group_id": ctx.group_a,
            "splits": [{"person_id": ctx.person_ids[3], "amount": 15.00}],
            "skip_split_sync": true,
        }),
    )
    .await;

    assert_eq!(
        response.status_code().as_u16(),
        422,
        "Create must not store a state that update would reject. Body: {:?}",
        response.text()
    );

    // ---- AND NOTHING MAY HAVE BEEN STORED ------------------------------------
    //
    // The first version of this test stopped at the status code, and would have passed
    // against a real defect: the transaction row was inserted BEFORE this validation
    // ran, with no enclosing database transaction, so a 422 left a committed ghost
    // transaction. Account balances are computed from transactions rather than stored,
    // so the balance was wrong by the full amount with no splits to explain it.
    //
    // Asserting the status is asserting the shape. Assert the ledger.
    let listed = get_authenticated(&ctx.server, "/api/v1/transactions", &ctx.token).await;
    assert_status(&listed, 200);
    let body: serde_json::Value = extract_json(listed);
    let rows = body["transactions"]
        .as_array()
        .or_else(|| body.as_array())
        .expect("transaction list should be an array")
        .clone();
    assert!(
        !rows
            .iter()
            .any(|row| row["title"] == "Group plus a stranger at create"),
        "A refused create must leave NO transaction behind, found: {:?}",
        rows.iter()
            .map(|row| row["title"].clone())
            .collect::<Vec<_>>()
    );
}

// ⛔ test_switching_groups_refuses_to_overwrite_hand_set_shares WAS HERE.
//
// Deleted 2026-12-12 for the same reason: a group switch sending no `splits` no longer
// re-divides anything, so there are no hand-set shares to protect, and the
// `shares_were_derived` detector it relied on is gone too.
//
// ⇒ What replaces it is the absence of the hazard rather than another refusal. Shares change
// only when a client sends them, and `validate_splits_sum` now bounds what it may send on
// THIS path as well as on create.

// ⛔ test_preview_of_an_empty_group_gives_the_whole_amount_to_the_payer WAS HERE.
//
// Deleted 2026-12-12 with the preview endpoint itself (`grep -c preview routes.rs` -> 0). It was
// the THIRD preview test to go; the other two are recorded at the top of this file, and this one
// was left behind, so it kept running against a route that no longer existed and failed by
// panicking inside axum-test's `.json()` on a non-JSON body.
//
// ⇒ IT WAS ALSO THE ONLY ASSERTION THAT A ZERO-MEMBER GROUP GIVES THE PAYER EVERYTHING.
// `equal_member_shares` handles it by construction (`if member_count == 0 { return Vec::new() }`)
// and no vector case covered it -- 0 of 8. So deleting it silently dropped a property, which is
// the third time in one evening that a deletion took an assertion with it.
//
// Replaced by a 0-member case in `shared/test-vectors/split-shares.json`, asserted in
// TypeScript and in Rust.
//
// ⛔ AND THE CLAIM HERE WAS INFLATED UNTIL A REVIEWER COUNTED IT. It said the case is asserted
// "in TypeScript, in Rust, and through the DB round-trip, and the range sweep covers it too" --
// four surfaces, of which **two are false**: the DB round-trip filters `members == 3` and the
// sweep runs `1..=12`, so zero members is excluded from both. The deletion was still sound,
// because the two real surfaces do hold the property; the inflation was in the bookkeeping.
//
// ⇒ A deletion is not done until you have named what asserted the property and what asserts it
// now -- and ⛔ the naming has to be CHECKED, not written from intent. This comment was the
// mechanism for that rule and it got the count wrong.

/// A duplicate group name is a 409, not a 500.
///
/// Pins a claim a code comment used to make while being false: it said `ApiError::from`
/// mapped a unique violation to a conflict, and no such mapping existed, so a second
/// group with the same name returned "An internal database error occurred". Where a
/// comment states a behaviour, a test has to hold it.
#[tokio::test]
async fn test_duplicate_group_name_is_a_conflict_not_a_server_error() {
    let ctx = setup_api_group_ctx("dupname").await;

    let response = post_authenticated(
        &ctx.server,
        "/api/v1/split-groups",
        &ctx.token,
        &json!({"name": "Group A"}),
    )
    .await;

    assert_eq!(
        response.status_code().as_u16(),
        409,
        "A duplicate name is the caller asking for something that exists, not a server \
         fault. Body: {:?}",
        response.text()
    );

    // Renaming onto another group's name is the same situation.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/split-groups/{}", ctx.group_b),
        &ctx.token,
        &json!({"name": "Group A"}),
    )
    .await;
    assert_eq!(
        response.status_code().as_u16(),
        409,
        "Renaming onto an existing name must also conflict. Body: {:?}",
        response.text()
    );

    // The same name under a DIFFERENT user is fine: uniqueness is per user.
    //
    // Uses a fresh name rather than "Group A", because every context's fixture already
    // creates "Group A" for its own user, so reusing it would collide on the second
    // user's OWN group and prove nothing about scoping.
    let shared_name = format!("Shared {}", Uuid::new_v4());
    let response = post_authenticated(
        &ctx.server,
        "/api/v1/split-groups",
        &ctx.token,
        &json!({"name": shared_name}),
    )
    .await;
    assert_status(&response, 201);

    let other = setup_api_group_ctx("dupname2").await;
    let response = post_authenticated(
        &other.server,
        "/api/v1/split-groups",
        &other.token,
        &json!({"name": shared_name}),
    )
    .await;
    assert_eq!(
        response.status_code().as_u16(),
        201,
        "Uniqueness is scoped to the user, so another user may reuse the name. Body: {:?}",
        response.text()
    );
}

/// An unknown field on a group request is REJECTED rather than silently ignored.
///
/// `#[serde(deny_unknown_fields)]` on the new request structs is a deliberate local
/// exception: there are zero occurrences anywhere else in `backend/src`, which is why
/// a typo'd field name elsewhere returns 200 and does nothing.
#[tokio::test]
async fn test_unknown_field_on_a_group_request_is_rejected() {
    let ctx = setup_api_group_ctx("unknown").await;

    let response = post_authenticated(
        &ctx.server,
        "/api/v1/split-groups",
        &ctx.token,
        &json!({"name": "Typo group", "persons_ids": [ctx.person_ids[0]]}),
    )
    .await;

    assert_eq!(
        response.status_code().as_u16(),
        422,
        "A misspelled field must not be silently dropped, body: {:?}",
        response.text()
    );
}

/// A group cannot be used, read, or edited by another user.
#[tokio::test]
async fn test_split_groups_are_scoped_to_their_owner() {
    let ctx = setup_api_group_ctx("owner").await;
    let other = setup_api_group_ctx("intruder").await;

    let response = get_authenticated(
        &ctx.server,
        &format!("/api/v1/split-groups/{}", other.group_a),
        &ctx.token,
    )
    .await;
    assert!(
        response.status_code().as_u16() >= 400,
        "Reading another user's group must fail, got {}",
        response.status_code()
    );

    // And it cannot be attached to a transaction either.
    let response = post_authenticated(
        &ctx.server,
        "/api/v1/transactions",
        &ctx.token,
        &json!({
            "account_id": ctx.account_id,
            "category_id": ctx.category_id,
            "title": "Borrowing someone else's group",
            "amount": -10.00,
            "date": "2026-12-01T12:00:00Z",
            "split_group_id": other.group_a,
            "skip_split_sync": true,
        }),
    )
    .await;
    assert!(
        response.status_code().as_u16() >= 400,
        "Using another user's group must fail, got {} body {:?}",
        response.status_code(),
        response.text()
    );
}

/// Group endpoints require authentication.
#[tokio::test]
async fn test_split_group_endpoints_require_auth() {
    let server = create_test_server().await;

    let response = get_unauthenticated(&server, "/api/v1/split-groups").await;
    assert_status(&response, 401);

    let response =
        post_unauthenticated(&server, "/api/v1/split-groups", &json!({"name": "Nope"})).await;
    assert_status(&response, 401);
}

/// A group cannot contain another user's person.
#[tokio::test]
async fn test_group_members_must_belong_to_the_owner() {
    let ctx = setup_api_group_ctx("memberowner").await;
    let other = setup_api_group_ctx("memberthief").await;

    let response = post_authenticated(
        &ctx.server,
        "/api/v1/split-groups",
        &ctx.token,
        &json!({"name": "Borrowed member", "person_ids": [other.person_ids[0]]}),
    )
    .await;

    assert!(
        response.status_code().as_u16() >= 400,
        "A group must not accept another user's person, got {}",
        response.status_code()
    );
}

/// The same person twice in one group is rejected rather than stored.
#[tokio::test]
async fn test_duplicate_member_is_rejected() {
    let ctx = setup_api_group_ctx("dupe").await;

    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/split-groups/{}/members", ctx.group_a),
        &ctx.token,
        &json!({"person_ids": [ctx.person_ids[0], ctx.person_ids[0]]}),
    )
    .await;

    assert_eq!(
        response.status_code().as_u16(),
        422,
        "A duplicate member must be refused, body: {:?}",
        response.text()
    );
}

/// ⛔ THE ASSERTION THE OTHER TWO CANNOT MAKE: what the DATABASE holds after a write.
///
/// The rule can be right in both languages and the ledger still wrong. That is not
/// hypothetical: shares of 0.495/0.495/0.51 on EUR 1.50 summed to exactly 1.50 as `f64` and
/// passed the old validator, then Postgres rounded each on insert to `DECIMAL(19,2)` and
/// stored 1.51 -- leaving the payer owing **-0.01**. Verified against the database.
#[tokio::test]
async fn test_stored_rows_round_trip_to_the_vector_figures() {
    #[derive(Debug, serde::Deserialize)]
    struct ShareCase {
        why: String,
        total: String,
        members: usize,
        shares: Vec<String>,
        payer: String,
    }
    #[derive(Debug, serde::Deserialize)]
    struct Vector {
        cases: Vec<ShareCase>,
    }
    let raw = std::fs::read_to_string("../shared/test-vectors/split-shares.json")
        .or_else(|_| std::fs::read_to_string("shared/test-vectors/split-shares.json"))
        .expect("shared split vector must be readable");
    let vector: Vector = serde_json::from_str(&raw).expect("vector must be valid JSON");
    let ctx = setup_api_group_ctx("vector").await;

    // ⛔ A FILTERED LOOP NEEDS A MATCH COUNT, OR THE FILTER CAN SILENTLY SELECT NOTHING.
    //
    // Change a fixture case from `members: 3` to `4` and this body stops executing while the
    // test stays green. The count is asserted after the loop.
    let mut round_tripped = 0usize;

    for case in vector.cases.iter().filter(|c| c.members == 3) {
        let total = BigDecimal::from_str(&case.total).expect("total parses");
        let shares = equal_member_shares(&total, 3);

        let body = serde_json::json!({
            "account_id": ctx.account_id,
            "category_id": ctx.category_id,
            "title": format!("vector: {}", case.why),
            "amount": -total.abs().to_string().parse::<f64>().expect("amount parses"),
            "date": "2026-12-01T12:00:00Z",
            "split_group_id": ctx.group_a,
            "skip_split_sync": true,
            "splits": ctx.person_ids.iter().take(3).zip(shares.iter())
                .map(|(p, s)| serde_json::json!({
                    "person_id": p,
                    "amount": s.to_string().parse::<f64>().expect("share parses"),
                }))
                .collect::<Vec<_>>(),
        });

        let response =
            post_authenticated(&ctx.server, "/api/v1/transactions", &ctx.token, &body).await;
        assert_status(&response, 201);
        let created: serde_json::Value = extract_json(response);
        let transaction_id =
            uuid::Uuid::parse_str(created["id"].as_str().expect("id")).expect("uuid");

        // By value, out of the database, after Postgres has applied DECIMAL(19,2).
        let stored = stored_splits(&ctx.pool, transaction_id);
        let stored_amounts: Vec<String> = stored
            .iter()
            .map(|(_, amount)| master_of_coin_backend::utils::decimal::money_string(amount))
            .collect();
        assert_eq!(
            stored_amounts, case.shares,
            "stored rows disagree with the vector for: {}",
            case.why
        );

        let stored_total: BigDecimal = stored.iter().map(|(_, a)| a.clone()).sum();
        let stored_payer = total.abs() - stored_total;
        assert_eq!(
            master_of_coin_backend::utils::decimal::money_string(&stored_payer),
            case.payer,
            "⛔ the payer's implied share, computed from what is STORED, disagrees for: {}",
            case.why
        );

        round_tripped += 1;
    }

    // ⛔ THE FILTER HAS TO HAVE MATCHED SOMETHING. Without this the whole loop is one
    // fixture edit away from asserting nothing at all, silently.
    assert!(
        round_tripped >= 3,
        "the DB round-trip must cover at least three 3-member fixture cases, covered {}",
        round_tripped
    );
}

/// A CREATE with a group stores the group AND the splits exactly as sent.
///
/// ⛔ THIS IS THE CENTRAL CLAIM OF THE WHOLE CHANGE, SO IT GETS ITS OWN TEST.
///
/// The owner ruled on 2026-12-12 that the frontend calculates and the backend validates. That
/// makes "the server stores what it was given" the property everything else rests on, and before
/// this test it was asserted only incidentally, inside tests whose subject was membership.
///
/// ⇒ The amounts here are deliberately NOT an equal split: 50/30/10 over a 90.00 transaction.
/// An equal split would pass even if the server re-derived the shares itself, so it cannot tell
/// "stored as sent" from "recomputed and happened to agree" — the same-unit cross-check error.
/// These numbers are ones no deriver would produce.
#[tokio::test]
async fn test_create_with_a_group_stores_the_group_and_the_splits_as_sent() {
    let ctx = setup_api_group_ctx("assent").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Uneven on purpose",
                "amount": -90.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 50.00},
                    {"person_id": ctx.person_ids[1], "amount": 30.00},
                    {"person_id": ctx.person_ids[2], "amount": 10.00},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        Some(ctx.group_a),
        "the group is recorded as WHICH group, even though it no longer drives the arithmetic"
    );

    // `stored_splits` sorts by amount, so this is the ascending order of what was sent.
    let stored = stored_splits(&ctx.pool, transaction_id);
    assert_eq!(
        stored
            .iter()
            .map(|(_, amount)| master_of_coin_backend::utils::decimal::money_string(amount))
            .collect::<Vec<_>>(),
        vec!["10.00", "30.00", "50.00"],
        "⛔ stored AS SENT. An equal split would not have detected a server-side re-derivation."
    );

    let people: Vec<Uuid> = stored.iter().map(|(person, _)| *person).collect();
    assert!(
        people.contains(&ctx.person_ids[0])
            && people.contains(&ctx.person_ids[1])
            && people.contains(&ctx.person_ids[2]),
        "every person sent must have a row"
    );
}

/// A REJECTED request changes nothing — the write is atomic.
///
/// ⛔ The surviving half of a test deleted earlier in this change. Validation refusing a bad
/// request is worth little if the refusal lands after a partial write: the transaction would
/// keep its old group with new splits, or splits with no group.
///
/// ⇒ The rejection is triggered by shares summing ABOVE the amount (100+100 against 90.00),
/// which `validate_splits_sum` refuses. Asserting the 422 alone would prove the guard fires;
/// what matters here is the three assertions AFTER it.
#[tokio::test]
async fn test_a_rejected_update_leaves_the_group_and_splits_untouched() {
    let ctx = setup_api_group_ctx("atomic").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Survives a refusal",
                "amount": -90.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 40.00},
                    {"person_id": ctx.person_ids[1], "amount": 20.00},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    let splits_before = stored_splits(&ctx.pool, transaction_id);
    let ids_before = stored_split_ids(&ctx.pool, transaction_id);
    let group_before = stored_split_group_id(&ctx.pool, transaction_id);
    assert_eq!(splits_before.len(), 2, "two rows before the refusal");

    // Shares summing to 200.00 against a 90.00 transaction, AND a group switch in the same
    // request, so a partial write would be visible in either field.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({
            "split_group_id": ctx.group_b,
            "splits": [
                {"person_id": ctx.person_ids[2], "amount": 100.00},
                {"person_id": ctx.person_ids[3], "amount": 100.00},
            ],
        }),
    )
    .await;
    assert_status(&response, 422);

    assert_eq!(
        stored_splits(&ctx.pool, transaction_id),
        splits_before,
        "⛔ the rejected splits must not have been written"
    );
    assert_eq!(
        stored_split_ids(&ctx.pool, transaction_id),
        ids_before,
        "⛔ and the original rows must not have been deleted and recreated"
    );
    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        group_before,
        "⛔ the group must not have switched to B on a refused request"
    );
}

/// Splits sent WITHOUT an amount, summing above the amount ALREADY STORED, are refused.
///
/// ⛔ THIS IS THE CASE THE DTO-LEVEL FIX WOULD HAVE MISSED, SO IT IS THE CASE THAT MATTERS.
///
/// `validate_splits_sum` ran only on create: it lives inside the `#[validate(schema(..))]`
/// attached to `CreateTransactionRequest`, and `UpdateTransactionRequest` had none. A PUT
/// could store splits totalling more than the transaction and the payer's implied share went
/// negative.
///
/// ⇒ Putting the same schema validator on the update DTO looks like the fix and is not:
/// `UpdateTransactionRequest.amount` is an `Option`, so a request that changes only the
/// shares carries no amount to compare against, and a DTO validator cannot read the stored
/// row. It would pass exactly this request.
///
/// So the body below sends **no `amount` at all** -- 60.00 + 60.00 = 120.00 against a stored
/// 90.00. If the guard is ever moved back to the DTO, this test goes red and the other one
/// (which does send an amount) stays green, which is the discrimination worth having.
#[tokio::test]
async fn test_splits_above_the_stored_amount_are_refused_with_no_amount_sent() {
    let ctx = setup_api_group_ctx("storedamt").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Stored amount is the yardstick",
                "amount": -90.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 30.00},
                    {"person_id": ctx.person_ids[1], "amount": 30.00},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();
    let splits_before = stored_splits(&ctx.pool, transaction_id);
    assert_eq!(splits_before.len(), 2);

    // No `amount` key. The sum must be checked against the stored -90.00.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({
            "splits": [
                {"person_id": ctx.person_ids[0], "amount": 60.00},
                {"person_id": ctx.person_ids[1], "amount": 60.00},
            ],
        }),
    )
    .await;
    assert_status(&response, 422);

    assert_eq!(
        stored_splits(&ctx.pool, transaction_id),
        splits_before,
        "⛔ a refused over-allocation must leave the stored shares exactly as they were"
    );
}

/// An amount-only `PUT` that still fits the stored rows is ACCEPTED, and the rows are untouched.
///
/// ⛔ THE ACCEPTANCE HALF OF B2's GUARD, WHICH SHIPPED WITHOUT ONE.
///
/// `test_splits_above_the_stored_amount_are_refused_with_no_amount_sent` asserts the guard
/// REFUSES. Nothing asserted it lets a legitimate edit through, and a polarity audit found
/// that: the amount-only-PUT property had exactly one test and it pointed one way.
///
/// ⇒ The standing rule is that every new refusal ships with an acceptance test one step
/// inside the boundary. That rule existed before this guard was written and the guard shipped
/// without obeying it.
///
/// ⛔ AND IT DOES NOT TOUCH THE `.abs()`, WHICH IS WHAT THIS DOC USED TO CLAIM.
///
/// It said "the stored rows are NEGATIVE". They are positive here: `is_income = amount > 0`
/// is false for an expense, so `signed_split_amount = split_amount.abs()` stores **+30.00**.
/// ⇒ So `row.amount.abs()` in the guard is a NO-OP on every expense, and deleting it would
/// leave this suite green. It is load-bearing only for INCOME, where rows are stored
/// negative -- and that case is covered by
/// `test_an_income_amount_only_update_below_the_split_total_is_refused` below, which exists
/// because a reviewer noticed this doc was describing the wrong sign.
#[tokio::test]
async fn test_an_amount_only_update_that_still_covers_the_rows_is_accepted() {
    let ctx = setup_api_group_ctx("amtonlyok").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Reduce but still covered",
                "amount": -90.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 30.00},
                    {"person_id": ctx.person_ids[1], "amount": 30.00},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();
    let before = stored_splits(&ctx.pool, transaction_id);
    assert_eq!(before.len(), 2);

    // 60.00 of splits against a new total of 70.00: still covered, so this must pass.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"amount": -70.00}),
    )
    .await;
    assert_status(&response, 200);

    assert_eq!(
        stored_splits(&ctx.pool, transaction_id),
        before,
        "an accepted amount-only edit must leave the split rows exactly as they were"
    );
}

/// The BOUNDARY: splits summing to exactly the new amount is accepted, payer share 0.00.
///
/// ⛔ THIS IS THE CASE A `>=` WOULD BREAK, AND NOTHING ELSE IN THE SUITE WOULD NOTICE.
///
/// `validate_splits_sum` compares `total > limit`. Write `>=` and every full allocation is
/// refused -- which is precisely the defect the f64 version had: it falsely rejected 13.3% of
/// exact full allocations while the suite stayed green, because there was a test that it
/// refused and none that it accepted.
///
/// ⇒ The contract legalises this explicitly: the payer has no stored row, so
/// `0 <= sum(splits) <= |amount|`, and the upper bound is INCLUSIVE. The shared fixture
/// asserts that on the CREATE path (`0.15 = 0.05 x3`, and two more). ⛔ It was asserted
/// nowhere on the UPDATE path until here -- B2 added a second path to the property and
/// carried only the refusal half across.
#[tokio::test]
async fn test_an_amount_only_update_to_exactly_the_split_total_is_accepted() {
    let ctx = setup_api_group_ctx("amtonlybound").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Exactly covered",
                "amount": -90.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 30.00},
                    {"person_id": ctx.person_ids[1], "amount": 30.00},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    // 30 + 30 == 60.00 exactly. The payer owes nothing, which is legal.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"amount": -60.00}),
    )
    .await;
    assert_status(&response, 200);

    let stored = stored_splits(&ctx.pool, transaction_id);
    let stored_total: BigDecimal = stored.iter().map(|(_, a)| a.abs()).sum();
    let payer = dec("60.00") - &stored_total;
    assert_eq!(
        master_of_coin_backend::utils::decimal::money_string(&payer),
        "0.00",
        "a full allocation leaves the payer owing exactly nothing, and that is ACCEPTED"
    );
}

/// A computed amount with NO splits is refused, not silently rounded.
///
/// ⛔ THE PATH THAT REACHED NO VALIDATOR AT ALL, WHICH IS WHY NO TEST INHERITED IT.
///
/// `validate_splits_sum` carries the amount's 2dp check, and two separate things kept this
/// request away from it: the call sat inside `if let Some(splits)` in
/// `validate_transaction_request`, and the amount check sat BELOW the empty-splits early
/// return. Either one alone was enough. ⇒ So `POST {"amount": -33.333333333333336}` with no
/// splits was accepted and Postgres stored -33.33.
///
/// ⛔ `utils/decimal.rs` states in bold that a computed number is REJECTED, NOT ROUNDED --
/// and on this path it was rounded, silently, which is the outcome the whole four-flip
/// rounding argument existed to prevent.
///
/// ⇒ Both halves are asserted here because both mutations point at this one test: restoring
/// the `if let`, or moving the check back below the early return, must each turn it red.
#[tokio::test]
async fn test_a_computed_amount_is_refused_with_and_without_splits() {
    let ctx = setup_api_group_ctx("computedamt").await;

    // 100.0 / 3.0 in f64. Its shortest round-tripping form has 15 significant decimals, so
    // `is_finer_than_cents` must refuse it.
    let computed = -33.333333333333336_f64;

    // ---- no splits: the path that reached no validator ---------------------------------
    let response = post_authenticated(
        &ctx.server,
        "/api/v1/transactions",
        &ctx.token,
        &json!({
            "account_id": ctx.account_id,
            "category_id": ctx.category_id,
            "title": "Computed, unsplit",
            "amount": computed,
            "date": "2026-12-01T12:00:00Z",
        }),
    )
    .await;
    assert_status(&response, 422);

    // ---- and with splits, which always reached it --------------------------------------
    let response = post_authenticated(
        &ctx.server,
        "/api/v1/transactions",
        &ctx.token,
        &json!({
            "account_id": ctx.account_id,
            "category_id": ctx.category_id,
            "title": "Computed, split",
            "amount": computed,
            "date": "2026-12-01T12:00:00Z",
            "split_group_id": ctx.group_a,
            "splits": [{"person_id": ctx.person_ids[0], "amount": 10.00}],
            "skip_split_sync": true,
        }),
    )
    .await;
    assert_status(&response, 422);

    // ⛔ And an ordinary 2dp amount on the same path must still be ACCEPTED -- the refusal
    // must not have been widened into refusing everything, which is the failure mode a
    // refusal-only pair cannot see.
    let response = post_authenticated(
        &ctx.server,
        "/api/v1/transactions",
        &ctx.token,
        &json!({
            "account_id": ctx.account_id,
            "category_id": ctx.category_id,
            "title": "Exact, unsplit",
            "amount": -33.33,
            "date": "2026-12-01T12:00:00Z",
        }),
    )
    .await;
    assert_status(&response, 201);
}

/// An amount-only `PUT` that drops BELOW the stored split total is REFUSED.
///
/// ⛔ THE REFUSAL HALF OF B2, WHICH WAS SPECIFIED AND THEN NOT BUILT.
///
/// The required behaviour is the mirror of `..._with_no_amount_sent` (amount sent, splits
/// NOT): a refusal. Two acceptance tests were written instead and the refusal was never added, so
/// every amount-only `PUT` in the whole integration suite asserted 200. ⇒ The one test cited
/// as covering this arm, `test_splits_above_the_stored_amount_are_refused_with_no_amount_sent`,
/// sends `splits` and no amount: that is the `Some` arm, which existed before this change.
/// **It has zero power over the arm this delta added.**
#[tokio::test]
async fn test_an_amount_only_update_below_the_split_total_is_refused() {
    let ctx = setup_api_group_ctx("amtonlyref").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Reduced below its splits",
                "amount": -90.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 30.00},
                    {"person_id": ctx.person_ids[1], "amount": 30.00},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();
    let before = stored_splits(&ctx.pool, transaction_id);

    // 60.00 of splits against a new total of 50.00. Accepting it would leave the payer's
    // implied share at -10.00 and push `owed_share: "-10.00"` upstream.
    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"amount": -50.00}),
    )
    .await;
    assert_status(&response, 422);

    assert_eq!(
        stored_splits(&ctx.pool, transaction_id),
        before,
        "a refused amount-only edit must leave the rows untouched"
    );
}

/// The INCOME twin, which is the only thing that exercises the `.abs()` in the guard.
///
/// ⛔ WITHOUT `.abs()` THIS IS THE CASE THAT REOPENS B2, AND NOTHING ELSE CATCHES IT.
///
/// For income (`amount > 0`) the rows are stored NEGATIVE: `-split_amount.abs()`. So a guard
/// that summed them raw would get `-60.00`, and `-60.00 > 50.00` is false -- every income
/// over-allocation would be accepted. ⇒ Every other test in this file creates an expense,
/// where the rows are positive and `.abs()` changes nothing, so the whole suite stays green
/// with the call deleted.
#[tokio::test]
async fn test_an_income_amount_only_update_below_the_split_total_is_refused() {
    let ctx = setup_api_group_ctx("incomeref").await;

    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": "Income split, reduced",
                "amount": 90.00,
                "date": "2026-12-01T12:00:00Z",
                "split_group_id": ctx.group_a,
                "splits": [
                    {"person_id": ctx.person_ids[0], "amount": 30.00},
                    {"person_id": ctx.person_ids[1], "amount": 30.00},
                ],
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    let transaction_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    // ⛔ Assert the sign first: if these are not negative, this test is not exercising the
    // `.abs()` and would pass for the wrong reason.
    let before = stored_splits(&ctx.pool, transaction_id);
    assert!(
        before.iter().all(|(_, a)| a < &dec("0")),
        "income split rows must be stored NEGATIVE, got {:?}",
        before
    );

    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"amount": 50.00}),
    )
    .await;
    assert_status(&response, 422);

    assert_eq!(
        stored_splits(&ctx.pool, transaction_id),
        before,
        "a refused income amount-only edit must leave the rows untouched"
    );
}

// ============================================================================
// Soft delete / restore keep the provider expense and the sync records in step
// (#115, #118)
// ============================================================================
//
// The owner's ruling on #115: a soft delete deletes the expense on the provider, and
// a restore brings it back: by undelete on Splitwise (same id, history intact), or by
// creating a new expense and re-pointing MOC's records on SplitPro, which has no
// undelete. Every assertion is BY VALUE on what the provider was asked to do and on
// the stored records, because the question is which branch ran.

fn sync_records(fx: &GroupFixture, transaction_id: Uuid) -> Vec<SplitSyncRecord> {
    SplitSyncRecordRepository::find_by_transaction_id(&fx.pool, transaction_id)
        .expect("Failed to load sync records")
}

/// Soft delete and restore exactly the way the handlers do: commit locally first, then
/// mirror the change on the provider.
async fn soft_delete(fx: &GroupFixture, transaction_id: Uuid) -> Result<(), String> {
    transaction_service::delete_transaction(&fx.pool, transaction_id, fx.user_id)
        .await
        .expect("Local soft delete must succeed");
    fx.service
        .on_transaction_soft_deleted(transaction_id)
        .await
        .map_err(|e| e.to_string())
}

async fn restore(fx: &GroupFixture, transaction_id: Uuid) -> Result<(), String> {
    transaction_service::restore_transaction(&fx.pool, transaction_id, fx.user_id)
        .await
        .expect("Local restore must succeed");
    fx.service
        .on_transaction_restored(transaction_id)
        .await
        .map_err(|e| e.to_string())
}

/// #118's probe, kept as written: drive the old per-split path the handler used, on a
/// soft-deleted transaction. Before the fix this UPDATED the expense (a varying number
/// of times) and destroyed all four records.
#[tokio::test]
async fn test_what_a_soft_delete_actually_does_to_the_provider() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_transaction_with_group(
        "Soft delete probe",
        "-100.00",
        "2026-12-01T12:00:00Z",
        Some(fx.group_id),
        &fx.person_ids,
    );
    fx.service
        .send_split(transaction)
        .await
        .expect("Initial push must succeed");
    let expense_id = fx.linked_expense_id(transaction).expect("must be linked");
    let split_ids = stored_split_ids(&fx.pool, transaction);
    assert_eq!(sync_records(&fx, transaction).len(), 4);

    // Exactly what delete_transaction does: flags only, split rows untouched.
    {
        let mut conn = fx.pool.get().unwrap();
        diesel::update(transactions::table.find(transaction))
            .set((
                transactions::is_deleted.eq(true),
                transactions::deleted_at.eq(Some(Utc::now())),
            ))
            .execute(&mut conn)
            .unwrap();
    }
    for split_id in &split_ids {
        fx.service
            .on_split_deleted(transaction, *split_id)
            .await
            .unwrap();
    }

    assert_eq!(
        fx.stub.deleted_expense_ids(),
        vec![expense_id.clone()],
        "A whole-transaction soft delete must DELETE the remote expense, exactly once."
    );
    assert!(
        fx.stub.updated_expense_ids().is_empty(),
        "A soft delete must not rewrite the expense other people can see."
    );
    let records = sync_records(&fx, transaction);
    assert_eq!(
        records.len(),
        4,
        "The sync records must survive a soft delete."
    );
    for record in &records {
        assert_eq!(record.sync_status, "deleted");
        assert_eq!(
            record.external_expense_id.as_deref(),
            Some(expense_id.as_str())
        );
        assert_eq!(record.last_error, None);
    }
}

/// Splitwise: delete, then undelete the ORIGINAL expense on restore. No new expense.
#[tokio::test]
async fn test_restore_undeletes_the_original_splitwise_expense() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Dinner", "-42.00", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).unwrap();

    soft_delete(&fx, transaction)
        .await
        .expect("remote delete must succeed");
    assert_eq!(fx.stub.deleted_expense_ids(), vec![expense_id.clone()]);
    assert!(
        !fx.stub.expense_ids().contains(&expense_id),
        "gone on the provider"
    );

    restore(&fx, transaction)
        .await
        .expect("remote restore must succeed");

    assert_eq!(fx.stub.undeleted_expense_ids(), vec![expense_id.clone()]);
    assert_eq!(
        fx.stub.created_count(),
        1,
        "restore must not create a second expense"
    );
    assert!(
        fx.stub.expense_ids().contains(&expense_id),
        "the original is back"
    );
    let records = sync_records(&fx, transaction);
    assert_eq!(records.len(), 4);
    for record in &records {
        assert_eq!(record.sync_status, "synced");
        assert_eq!(
            record.external_expense_id.as_deref(),
            Some(expense_id.as_str())
        );
    }
}

fn splitpro_fixture() -> GroupFixture {
    setup_group_fixture(GroupFixtureOptions {
        provider_type: SplitProviderType::SplitPro,
        map_group: false,
        shape: ProviderGroupShape::NotSupported,
        ..GroupFixtureOptions::default()
    })
}

/// SplitPro has no undelete: restore creates a NEW expense and re-points every record
/// at it, so no record is left on the deleted one.
#[tokio::test]
async fn test_restore_on_splitpro_asks_before_adding_a_new_expense() {
    let fx = splitpro_fixture();
    let transaction = fx.add_transaction_with_group(
        "Groceries",
        "-30.00",
        "2026-12-01T12:00:00Z",
        None,
        &fx.person_ids[..2],
    );
    fx.service.send_split(transaction).await.unwrap();
    let old_id = fx.linked_expense_id(transaction).unwrap();

    soft_delete(&fx, transaction)
        .await
        .expect("remote delete must succeed");
    assert_eq!(fx.stub.deleted_expense_ids(), vec![old_id.clone()]);
    for record in sync_records(&fx, transaction) {
        assert_eq!(record.sync_status, "deleted");
        assert_eq!(record.external_expense_id.as_deref(), Some(old_id.as_str()));
    }

    restore(&fx, transaction)
        .await
        .expect("remote restore must succeed");

    assert!(
        fx.stub.undeleted_expense_ids().is_empty(),
        "SplitPro cannot undelete"
    );
    assert_eq!(
        fx.stub.created_count(),
        1,
        "a restore adds nothing by itself"
    );
    for record in sync_records(&fx, transaction) {
        assert_eq!(record.sync_status, "pending");
        assert_eq!(record.external_expense_id, None, "that expense is gone");
    }

    fx.service.send_split(transaction).await.unwrap();
    assert_eq!(fx.stub.created_count(), 2, "exactly one new expense");
    let records = sync_records(&fx, transaction);
    assert_eq!(records.len(), 2);
    let new_id = records[0].external_expense_id.clone().expect("re-pointed");
    assert_ne!(new_id, old_id);
    assert!(fx.stub.expense_ids().contains(&new_id));
    for record in &records {
        assert_eq!(record.sync_status, "synced");
        assert_eq!(record.external_expense_id.as_deref(), Some(new_id.as_str()));
    }
}

/// A failed remote delete is visible (failed record with the reason, id kept), and
/// retrying it retries the DELETE, never a push that would bring the expense back.
#[tokio::test]
async fn test_failed_remote_delete_is_recorded_and_retry_deletes() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Taxi", "-18.40", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).unwrap();

    fx.stub.fail_deletes(Some("provider is down"));
    let error = soft_delete(&fx, transaction)
        .await
        .expect_err("must report the failure");
    assert!(error.contains("provider is down"), "{}", error);
    let records = sync_records(&fx, transaction);
    for record in &records {
        assert_eq!(record.sync_status, "failed");
        assert_eq!(
            record.external_expense_id.as_deref(),
            Some(expense_id.as_str())
        );
        assert!(
            record
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("provider is down"),
            "the reason must be stored: {:?}",
            record.last_error
        );
    }

    fx.stub.fail_deletes(None);
    let retried = fx.service.retry_failed_sync(records[0].id).await.unwrap();

    assert_eq!(retried.sync_status, "deleted");
    assert_eq!(
        fx.stub.deleted_expense_ids(),
        vec![expense_id.clone(), expense_id.clone()]
    );
    assert_eq!(
        fx.stub.created_count(),
        1,
        "retry must not push a new expense"
    );
    assert!(fx.stub.updated_expense_ids().is_empty());
    for record in sync_records(&fx, transaction) {
        assert_eq!(record.sync_status, "deleted");
        assert_eq!(record.last_error, None);
    }
}

/// A login token for the fixture's user, for the tests that go through a real handler.
fn fixture_token(fx: &GroupFixture) -> String {
    let user = {
        let mut conn = fx.pool.get().unwrap();
        master_of_coin_backend::schema::users::table
            .find(fx.user_id)
            .first::<master_of_coin_backend::models::User>(&mut conn)
            .unwrap()
    };
    generate_test_token(&user, &create_test_jwt_config())
}

/// DELETE /transactions/:id?is_permanent=true through the real handler, with the
/// fixture's stub as the app's split sync service (#116).
async fn permanent_delete_via_api(fx: &GroupFixture, transaction_id: Uuid) -> (u16, String) {
    let token = fixture_token(fx);
    let server = create_test_server_with_split_sync(fx.service.clone()).await;
    let response = delete_authenticated(
        &server,
        &format!("/api/v1/transactions/{}?is_permanent=true", transaction_id),
        &token,
    )
    .await;
    (response.status_code().as_u16(), response.text())
}

fn transaction_exists(fx: &GroupFixture, transaction_id: Uuid) -> bool {
    let mut conn = fx.pool.get().unwrap();
    transactions::table
        .find(transaction_id)
        .count()
        .get_result::<i64>(&mut conn)
        .unwrap()
        == 1
}

/// A permanent delete takes the sync records with it, and they are MOC's only pointer
/// to the remote expense. Before #116 a trashed transaction whose remote delete had
/// failed was permanently deleted anyway: the expense stayed live on the provider and
/// the failed record that showed it vanished. Now the owed delete is finished first;
/// while it still fails, the transaction stays in the trash with the failure visible.
#[tokio::test]
async fn test_permanent_delete_finishes_an_owed_remote_delete_first() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Ferry", "-27.60", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).unwrap();

    fx.stub.fail_deletes(Some("provider is down"));
    soft_delete(&fx, transaction)
        .await
        .expect_err("the remote delete fails");

    let (status, body) = permanent_delete_via_api(&fx, transaction).await;
    assert_eq!(status, 502, "{}", body);
    assert!(body.contains("provider is down"), "{}", body);
    assert!(
        transaction_exists(&fx, transaction),
        "the transaction must stay in the trash while its expense is still live"
    );
    let records = sync_records(&fx, transaction);
    assert!(!records.is_empty(), "the records must survive");
    for record in &records {
        assert_eq!(record.sync_status, "failed");
        assert_eq!(
            record.external_expense_id.as_deref(),
            Some(expense_id.as_str())
        );
        assert!(
            record
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("provider is down"),
            "{:?}",
            record.last_error
        );
    }
    assert!(fx.stub.expense_ids().contains(&expense_id));

    fx.stub.fail_deletes(None);
    let (status, body) = permanent_delete_via_api(&fx, transaction).await;
    assert_eq!(status, 204, "{}", body);
    assert!(!transaction_exists(&fx, transaction));
    assert!(
        !fx.stub.expense_ids().contains(&expense_id),
        "the expense is gone on the provider before its records are"
    );
}

/// The usual case: the soft delete already deleted the expense, so the permanent
/// delete must not call the provider again (no second delete).
#[tokio::test]
async fn test_permanent_delete_after_a_clean_soft_delete_does_not_delete_again() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Museum", "-31.20", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).unwrap();
    soft_delete(&fx, transaction).await.unwrap();
    assert_eq!(fx.stub.deleted_expense_ids(), vec![expense_id.clone()]);

    let (status, body) = permanent_delete_via_api(&fx, transaction).await;
    assert_eq!(status, 204, "{}", body);
    assert!(!transaction_exists(&fx, transaction));
    assert_eq!(fx.stub.deleted_expense_ids(), vec![expense_id]);
}

/// #143: a permanent delete of a LIVE (never trashed) split transaction would drop
/// the sync records, MOC's only pointer to the remote expense, while the expense stays
/// live on the provider. It is refused before anything is touched: the transaction,
/// its records and the expense all stay, and the trash-first path still deletes the
/// expense before its records go (PRINCIPLES.md 1).
#[tokio::test]
async fn test_permanent_delete_of_a_live_split_transaction_is_refused() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Kayak", "-48.30", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).unwrap();

    let (status, body) = permanent_delete_via_api(&fx, transaction).await;
    assert_eq!(status, 400, "{}", body);
    assert!(body.contains("not in trash"), "{}", body);
    assert!(transaction_exists(&fx, transaction));
    let records = sync_records(&fx, transaction);
    assert!(!records.is_empty(), "the records must survive");
    for record in &records {
        assert_eq!(record.sync_status, "synced");
        assert_eq!(
            record.external_expense_id.as_deref(),
            Some(expense_id.as_str())
        );
    }
    assert!(fx.stub.expense_ids().contains(&expense_id));
    assert!(fx.stub.deleted_expense_ids().is_empty());

    soft_delete(&fx, transaction).await.unwrap();
    let (status, body) = permanent_delete_via_api(&fx, transaction).await;
    assert_eq!(status, 204, "{}", body);
    assert!(!transaction_exists(&fx, transaction));
    assert!(!fx.stub.expense_ids().contains(&expense_id));
    assert_eq!(fx.stub.deleted_expense_ids(), vec![expense_id]);
}

// ── The worker's trash purge (#163) ──────────────────────────────────────────────
//
// The purge sweeps EVERY user's rows trashed before a cutoff. These tests park their
// own rows far in the past (`PURGE_TRASHED_AT`, which nothing else uses), sweep with a
// cutoff just after it, and leave nothing behind there. The lock keeps them from
// sweeping each other's rows mid-test.

static PURGE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const PURGE_TRASHED_AT: &str = "1990-01-01T00:00:00Z";
const PURGE_CUTOFF: &str = "1990-01-02T00:00:00Z";

/// Move a trashed transaction's `deleted_at` to `PURGE_TRASHED_AT`, past retention.
fn age_in_trash(fx: &GroupFixture, transaction_id: Uuid) {
    let at: DateTime<Utc> = PURGE_TRASHED_AT.parse().unwrap();
    let mut conn = fx.pool.get().unwrap();
    diesel::update(transactions::table.find(transaction_id))
        .set(transactions::deleted_at.eq(Some(at)))
        .execute(&mut conn)
        .unwrap();
}

async fn run_trash_purge(fx: &GroupFixture) -> trash_purge_service::PurgeOutcome {
    trash_purge_service::purge_expired_soft_deleted(
        &fx.pool,
        Some(&fx.service),
        PURGE_CUTOFF.parse().unwrap(),
    )
    .await
    .expect("the purge runs")
}

fn split_count(fx: &GroupFixture, transaction_id: Uuid) -> i64 {
    let mut conn = fx.pool.get().unwrap();
    transaction_splits::table
        .filter(transaction_splits::transaction_id.eq(transaction_id))
        .count()
        .get_result(&mut conn)
        .unwrap()
}

/// #163: the worker purge used to hard-delete a trashed transaction whose remote
/// delete was still owed (records `failed` after a provider outage at soft-delete
/// time). The records cascaded away with the splits, so the expense stayed live on the
/// provider and the failed record that showed it vanished. Now the purge finishes the
/// owed delete first and KEEPS the transaction in the trash while it still fails; the
/// next run, with the provider back, deletes the expense and then purges.
#[tokio::test]
async fn test_trash_purge_keeps_a_transaction_whose_remote_delete_is_still_owed() {
    let _lock = PURGE_LOCK.lock().await;
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Gondola", "-39.70", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).unwrap();

    fx.stub.fail_deletes(Some("provider is down"));
    soft_delete(&fx, transaction)
        .await
        .expect_err("the remote delete fails");
    age_in_trash(&fx, transaction);

    let outcome = run_trash_purge(&fx).await;
    assert_eq!(outcome.purged, 0, "{:?}", outcome);
    assert_eq!(outcome.kept_owed_remote_delete, 1, "{:?}", outcome);
    assert!(
        transaction_exists(&fx, transaction),
        "the transaction must stay in the trash while its expense is still live"
    );
    let records = sync_records(&fx, transaction);
    assert!(!records.is_empty(), "the failed records must survive");
    for record in &records {
        assert_eq!(record.sync_status, "failed");
        assert_eq!(
            record.external_expense_id.as_deref(),
            Some(expense_id.as_str())
        );
        assert!(
            record
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("provider is down"),
            "{:?}",
            record.last_error
        );
    }
    assert!(fx.stub.expense_ids().contains(&expense_id));

    fx.stub.fail_deletes(None);
    let outcome = run_trash_purge(&fx).await;
    assert_eq!(outcome.purged, 1, "{:?}", outcome);
    assert_eq!(outcome.kept_owed_remote_delete, 0, "{:?}", outcome);
    assert!(!transaction_exists(&fx, transaction));
    assert!(
        !fx.stub.expense_ids().contains(&expense_id),
        "the expense is gone on the provider before its records are"
    );
}

/// The usual case: the soft delete already deleted the expense, so the purge removes
/// the transaction without calling the provider a second time.
#[tokio::test]
async fn test_trash_purge_after_a_clean_soft_delete_does_not_delete_again() {
    let _lock = PURGE_LOCK.lock().await;
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Funicular", "-12.90", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).unwrap();
    soft_delete(&fx, transaction).await.unwrap();
    age_in_trash(&fx, transaction);

    let outcome = run_trash_purge(&fx).await;
    assert_eq!(outcome.purged, 1, "{:?}", outcome);
    assert!(!transaction_exists(&fx, transaction));
    assert_eq!(split_count(&fx, transaction), 0);
    assert_eq!(fx.stub.deleted_expense_ids(), vec![expense_id]);
}

/// #163: the purge used to delete the splits, the debt metadata and the transaction
/// each on its own pooled connection, so a failure part-way left the splits (and their
/// sync records) deleted under a transaction still in the trash. It is now one DB
/// transaction: when the last write fails, nothing is deleted.
#[tokio::test]
async fn test_trash_purge_is_all_or_nothing() {
    let _lock = PURGE_LOCK.lock().await;
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Cable car", "-22.10", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    soft_delete(&fx, transaction).await.unwrap();
    age_in_trash(&fx, transaction);
    let splits_before = split_count(&fx, transaction);
    let records_before = sync_records(&fx, transaction).len();
    assert!(splits_before > 0 && records_before > 0);

    {
        let _fail = InjectedWriteFailure::new(
            &fx.pool,
            "DELETE",
            "transactions",
            &format!("OLD.id = '{}'", transaction),
        );
        let outcome = run_trash_purge(&fx).await;
        assert_eq!(outcome.purged, 0, "{:?}", outcome);
        assert_eq!(outcome.failed, 1, "{:?}", outcome);
    }

    assert!(transaction_exists(&fx, transaction));
    assert_eq!(
        split_count(&fx, transaction),
        splits_before,
        "the splits must not be deleted under a transaction that stays"
    );
    assert_eq!(sync_records(&fx, transaction).len(), records_before);

    let outcome = run_trash_purge(&fx).await;
    assert_eq!(outcome.purged, 1, "{:?}", outcome);
    assert!(!transaction_exists(&fx, transaction));
}

/// A failed Splitwise undelete is visible, and retrying it undeletes the ORIGINAL.
#[tokio::test]
async fn test_failed_undelete_is_recorded_and_retry_restores_the_original() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Cinema", "-27.50", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).unwrap();
    soft_delete(&fx, transaction).await.unwrap();

    fx.stub.fail_undeletes(Some("rate limited"));
    let error = restore(&fx, transaction)
        .await
        .expect_err("must report the failure");
    assert!(error.contains("rate limited"), "{}", error);
    let records = sync_records(&fx, transaction);
    for record in &records {
        assert_eq!(record.sync_status, "failed");
        assert_eq!(
            record.external_expense_id.as_deref(),
            Some(expense_id.as_str())
        );
        assert!(
            record
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("rate limited")
        );
    }

    fx.stub.fail_undeletes(None);
    let retried = fx.service.retry_failed_sync(records[0].id).await.unwrap();

    assert_eq!(retried.sync_status, "synced");
    assert_eq!(
        fx.stub.undeleted_expense_ids(),
        vec![expense_id.clone(), expense_id.clone()]
    );
    assert_eq!(
        fx.stub.created_count(),
        1,
        "the original came back; nothing new"
    );
    for record in sync_records(&fx, transaction) {
        assert_eq!(record.sync_status, "synced");
        assert_eq!(
            record.external_expense_id.as_deref(),
            Some(expense_id.as_str())
        );
        assert_eq!(record.last_error, None);
    }
}

/// A failed SplitPro re-create leaves no record pointing at the deleted expense, and a
/// retry creates the new one.
#[tokio::test]
async fn test_a_new_expense_that_fails_after_a_restore_can_be_tried_again() {
    let fx = splitpro_fixture();
    let transaction = fx.add_transaction_with_group(
        "Lunch",
        "-16.20",
        "2026-12-01T12:00:00Z",
        None,
        &fx.person_ids[..1],
    );
    fx.service.send_split(transaction).await.unwrap();
    let old_id = fx.linked_expense_id(transaction).unwrap();
    soft_delete(&fx, transaction).await.unwrap();

    fx.stub.fail_creates(Some("splitpro unavailable"));
    restore(&fx, transaction).await.unwrap();
    let error = fx
        .service
        .send_split(transaction)
        .await
        .expect_err("must report the failure")
        .to_string();
    assert!(error.contains("splitpro unavailable"), "{}", error);
    let records = sync_records(&fx, transaction);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].sync_status, "failed");
    assert_eq!(
        records[0].external_expense_id, None,
        "a record must never be left pointing at a deleted expense"
    );
    assert!(
        records[0]
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("splitpro unavailable")
    );

    fx.stub.fail_creates(None);
    let retried = fx.service.retry_failed_sync(records[0].id).await.unwrap();

    assert_eq!(retried.sync_status, "synced");
    let new_id = retried
        .external_expense_id
        .expect("linked to the new expense");
    assert_ne!(new_id, old_id);
    assert_eq!(fx.stub.created_count(), 2);
}

/// Deleting an already-trashed transaction again, or restoring twice, does not touch
/// the provider again.
#[tokio::test]
async fn test_repeat_delete_and_restore_are_no_ops_on_the_provider() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Bowling", "-55.00", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();

    soft_delete(&fx, transaction).await.unwrap();
    fx.service
        .on_transaction_soft_deleted(transaction)
        .await
        .unwrap();
    assert_eq!(fx.stub.deleted_expense_ids().len(), 1);

    restore(&fx, transaction).await.unwrap();
    fx.service
        .on_transaction_restored(transaction)
        .await
        .unwrap();
    assert_eq!(fx.stub.undeleted_expense_ids().len(), 1);
    assert_eq!(fx.stub.created_count(), 1);
}

// ============================================================================
// #109: un-splitting deletes the shared expense, after the edit commits
// ============================================================================
//
// The owner's ruling (PRINCIPLES.md principle 1): "Removing the split deletes it", and
// the provider-side delete fires only after the local change has committed, with a
// failure left visible as a failed sync record. Emptying the splits used to cascade the
// sync records away and leave the expense billing people upstream with no pointer to it.

/// Every record anchored on the transaction by an un-split, whatever its status.
fn released_records(fx: &GroupFixture, transaction_id: Uuid) -> Vec<SplitSyncRecord> {
    use master_of_coin_backend::schema::split_sync_records;
    let mut conn = fx.pool.get().unwrap();
    split_sync_records::table
        .filter(split_sync_records::released_transaction_id.eq(transaction_id))
        .load::<SplitSyncRecord>(&mut conn)
        .unwrap()
}

/// The lost create filed its expense in the group, so clearing the group in the edit that
/// follows still moves the expense out of it (#261).
#[tokio::test]
async fn test_clearing_the_group_after_a_lost_create_moves_the_expense_out() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Thai massage", "-100.00", "2026-12-01T12:00:00Z");
    fx.stub.lose_create_responses(true);
    fx.service
        .send_split(transaction)
        .await
        .expect_err("The lost response is reported as a failure");
    fx.stub.lose_create_responses(false);

    let request: master_of_coin_backend::models::UpdateTransactionRequest =
        serde_json::from_value(json!({ "split_group_id": null })).expect("request");
    transaction_service::update_transaction(&fx.pool, transaction, fx.user_id, request)
        .await
        .expect("Clearing the group must succeed");
    fx.service
        .sync_on_update(transaction)
        .await
        .expect("The sync succeeds");

    assert_eq!(fx.stub.created_count(), 1);
    assert_eq!(fx.stub.updated_expense_ids(), ["stub-expense-1"]);
    assert_eq!(fx.stub.updated_removals(), [true]);
}

/// PUT the splits exactly the way the handler does: commit locally, THEN sync.
async fn put_splits(
    fx: &GroupFixture,
    transaction_id: Uuid,
    splits: serde_json::Value,
) -> Result<(), String> {
    let request: master_of_coin_backend::models::UpdateTransactionRequest =
        serde_json::from_value(json!({ "splits": splits })).expect("request");
    transaction_service::update_transaction(&fx.pool, transaction_id, fx.user_id, request)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tokio::test]
async fn test_emptying_splits_deletes_the_remote_expense_once_after_the_commit() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Shared dinner", "-100.00", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).expect("linked");
    assert_eq!(sync_records(&fx, transaction).len(), 4);

    put_splits(&fx, transaction, json!([]))
        .await
        .expect("Un-splitting must be allowed");

    // Committed locally; nothing has been sent yet.
    assert!(stored_splits(&fx.pool, transaction).is_empty());
    assert!(
        fx.stub.deleted_expense_ids().is_empty(),
        "The provider must not be called from inside the edit"
    );
    let released = released_records(&fx, transaction);
    assert_eq!(
        released.len(),
        1,
        "One record per released expense must survive the split delete, not one per split"
    );
    assert_eq!(released[0].transaction_split_id, None);
    assert_eq!(released[0].sync_status, "pending");
    assert_eq!(
        released[0].external_expense_id.as_deref(),
        Some(expense_id.as_str())
    );

    // What the PUT handler runs after the commit.
    fx.service
        .sync_on_update(transaction)
        .await
        .expect("The release must succeed");

    assert_eq!(
        fx.stub.deleted_expense_ids(),
        vec![expense_id.clone()],
        "Un-splitting must delete the shared expense, exactly once"
    );
    assert!(fx.stub.updated_expense_ids().is_empty());
    assert_eq!(fx.stub.created_count(), 1);
    let released = released_records(&fx, transaction);
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].sync_status, "deleted");
    assert_eq!(released[0].last_error, None);

    // Nothing is left to release: a later edit never deletes it twice.
    fx.service.sync_on_update(transaction).await.unwrap();
    assert_eq!(fx.stub.deleted_expense_ids().len(), 1);
}

/// Dropping some people (not all) updates the same expense and releases nothing.
#[tokio::test]
async fn test_dropping_some_people_updates_the_expense_and_deletes_nothing() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_transaction_with_group(
        "Fewer people",
        "-90.00",
        "2026-12-01T12:00:00Z",
        None,
        &fx.person_ids[..3],
    );
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).expect("linked");

    put_splits(
        &fx,
        transaction,
        json!([{ "person_id": fx.person_ids[0], "amount": "45.00" }]),
    )
    .await
    .unwrap();
    fx.service.sync_on_update(transaction).await.unwrap();

    assert!(fx.stub.deleted_expense_ids().is_empty());
    assert_eq!(fx.stub.updated_expense_ids(), vec![expense_id.clone()]);
    assert!(released_records(&fx, transaction).is_empty());
    assert_eq!(fx.linked_expense_id(transaction), Some(expense_id));
}

/// A failed delete leaves MOC correct (splits gone) and the divergence visible: a
/// failed record with the reason, which a retry turns into the DELETE again.
#[tokio::test]
async fn test_failed_unsplit_delete_is_recorded_and_retry_deletes() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Groceries", "-64.20", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).expect("linked");

    fx.stub.fail_deletes(Some("provider is down"));
    put_splits(&fx, transaction, json!([])).await.unwrap();
    let error = fx
        .service
        .sync_on_update(transaction)
        .await
        .expect_err("A failed release must be reported")
        .to_string();
    assert!(error.contains("provider is down"), "{}", error);

    assert!(
        stored_splits(&fx.pool, transaction).is_empty(),
        "MOC stays correct"
    );
    let released = released_records(&fx, transaction);
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].sync_status, "failed");
    assert_eq!(
        released[0].external_expense_id.as_deref(),
        Some(expense_id.as_str())
    );
    assert!(
        released[0]
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("provider is down"),
        "the reason must be stored: {:?}",
        released[0].last_error
    );

    fx.stub.fail_deletes(None);
    let retried = fx
        .service
        .retry_failed_sync(released[0].id)
        .await
        .expect("retry must delete the expense");
    assert_eq!(retried.sync_status, "deleted");
    assert_eq!(retried.last_error, None);
    assert_eq!(
        fx.stub.deleted_expense_ids().last(),
        Some(&expense_id),
        "the retry must be the DELETE"
    );
    assert!(fx.stub.updated_expense_ids().is_empty());
    assert_eq!(fx.stub.created_count(), 1, "and never a push");
}

/// A refused edit rolls the release back with everything else and never reaches the
/// provider.
#[tokio::test]
async fn test_a_refused_unsplit_never_reaches_the_provider() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_transaction_with_group(
        "Two expenses",
        "-50.00",
        "2026-12-01T12:00:00Z",
        None,
        &fx.person_ids[..2],
    );
    // Two rows pointing at two different expenses on one provider: emptying the splits
    // is refused inside the edit, because it cannot say which expense survives.
    fx.link_split_to_expense(fx.person_ids[0], transaction, "7000001");
    fx.link_split_to_expense(fx.person_ids[1], transaction, "7000002");

    let error = put_splits(&fx, transaction, json!([]))
        .await
        .expect_err("must be refused");
    assert!(error.contains("more than one expense"), "{}", error);

    assert_eq!(stored_splits(&fx.pool, transaction).len(), 2);
    assert_eq!(sync_records(&fx, transaction).len(), 2);
    assert!(released_records(&fx, transaction).is_empty());
    fx.service.release_expenses(transaction).await.unwrap();
    assert!(fx.stub.deleted_expense_ids().is_empty());
}

/// An expense linked to a split again before its delete is retried is in use, so the
/// retry must not delete it.
#[tokio::test]
async fn test_a_released_expense_that_is_linked_again_is_never_deleted() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_transaction_with_group(
        "Relinked",
        "-20.00",
        "2026-12-01T12:00:00Z",
        None,
        &fx.person_ids[..1],
    );
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).expect("linked");

    fx.stub.fail_deletes(Some("provider is down"));
    put_splits(&fx, transaction, json!([])).await.unwrap();
    let _ = fx.service.sync_on_update(transaction).await;
    let released = released_records(&fx, transaction);
    assert_eq!(released[0].sync_status, "failed");
    let attempts = fx.stub.deleted_expense_ids().len();

    // Split again and linked to the same expense.
    put_splits(
        &fx,
        transaction,
        json!([{ "person_id": fx.person_ids[0], "amount": "10.00" }]),
    )
    .await
    .unwrap();
    fx.link_split_to_expense(fx.person_ids[0], transaction, &expense_id);

    fx.stub.fail_deletes(None);
    let _ = fx.service.retry_failed_sync(released[0].id).await;
    assert_eq!(
        fx.stub.deleted_expense_ids().len(),
        attempts,
        "an expense a split links again must never be deleted"
    );
    assert!(released_records(&fx, transaction).is_empty());
}

// ============================================================================
// #91: changing WHO a split is with never leaves the old person's expense live
// ============================================================================

/// The external user ids an expense on the stub currently names.
fn expense_user_ids(stub: &StubSplitProvider, expense_id: &str) -> Vec<String> {
    let mut ids: Vec<String> = stub
        .expenses()
        .into_iter()
        .find(|e| e.external_expense_id == expense_id)
        .expect("the expense must exist on the stub")
        .users
        .into_iter()
        .map(|u| u.external_user_id)
        .collect();
    ids.sort();
    ids
}

/// The #91 repro: split with Arpit, then edit the split to Nikil. Both are mapped to the
/// same provider. The edit must not leave Arpit's expense live next to a new one for
/// Nikil: the ONE expense is updated to name Nikil instead of Arpit.
#[tokio::test]
async fn test_changing_the_person_updates_the_one_expense_instead_of_orphaning_it() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let (arpit, nikil) = (fx.person_ids[0], fx.person_ids[1]);
    let transaction = fx.add_transaction_with_group(
        "Arpit dinner",
        "-500.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit],
    );
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).expect("linked");
    assert!(expense_user_ids(&fx.stub, &expense_id).contains(&fx.member_external_ids[0]));

    put_splits(
        &fx,
        transaction,
        json!([{ "person_id": nikil, "amount": "250.00" }]),
    )
    .await
    .expect("Changing the person must be allowed");
    fx.service.sync_on_update(transaction).await.unwrap();

    assert_eq!(
        fx.stub.created_count(),
        1,
        "Changing the person must not create a second expense next to the first"
    );
    assert_eq!(fx.stub.updated_expense_ids(), vec![expense_id.clone()]);
    assert!(fx.stub.deleted_expense_ids().is_empty());
    let users = expense_user_ids(&fx.stub, &expense_id);
    assert!(
        !users.contains(&fx.member_external_ids[0]),
        "Arpit must no longer be billed on the provider: {:?}",
        users
    );
    assert!(users.contains(&fx.member_external_ids[1]), "{:?}", users);
    assert_eq!(fx.linked_expense_id(transaction), Some(expense_id));
}

/// The same edit when Arpit and Nikil are mapped to DIFFERENT providers. Nobody left on
/// the transaction shares Arpit's expense, so it is deleted on its provider after the
/// edit commits, and Nikil gets his own expense on his provider. This used to refuse
/// the edit outright (422), so the person could not be changed at all.
#[tokio::test]
async fn test_changing_the_person_across_providers_deletes_the_old_expense() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];

    // Nikil, mapped to a second provider (SplitPro) only.
    let (splitpro_id, nikil) = {
        let mut conn = fx.pool.get().unwrap();
        let encrypted = encryption::encrypt_credentials(&json!({
            "splitpro_user_id": 900001,
            "splitpro_user_name": "Group Payer",
            "api_key": "stub-token",
        }))
        .unwrap();
        let provider = diesel::insert_into(split_providers::table)
            .values(&NewSplitProvider {
                user_id: fx.user_id,
                provider_type: SplitProviderType::SplitPro,
                credentials: json!({"encrypted": encrypted}),
                is_active: true,
            })
            .get_result::<SplitProvider>(&mut conn)
            .unwrap();
        let nikil = PersonFactory::new(fx.user_id)
            .name("Nikil")
            .build(&mut conn);
        diesel::insert_into(person_split_configs::table)
            .values(&NewPersonSplitConfig {
                person_id: nikil.id,
                split_provider_id: provider.id,
                external_user_id: "sp-nikil".to_string(),
            })
            .execute(&mut conn)
            .unwrap();
        (provider.id, nikil.id)
    };
    let splitpro = Arc::new(StubSplitProvider::new(SplitProviderType::SplitPro));
    let mut providers: HashMap<SplitProviderType, Arc<dyn SplitProviderImpl>> = HashMap::new();
    providers.insert(SplitProviderType::Splitwise, fx.stub.clone());
    providers.insert(SplitProviderType::SplitPro, splitpro.clone());
    let service = SplitSyncService::with_providers(fx.pool.clone(), providers);

    let transaction = fx.add_transaction_with_group(
        "Arpit lunch",
        "-500.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit],
    );
    service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).expect("linked");

    put_splits(
        &fx,
        transaction,
        json!([{ "person_id": nikil, "amount": "250.00" }]),
    )
    .await
    .expect("Changing the person to someone on another provider must be allowed");
    assert!(
        fx.stub.deleted_expense_ids().is_empty(),
        "The provider must not be called from inside the edit"
    );
    service.sync_on_update(transaction).await.unwrap();

    assert_eq!(
        fx.stub.deleted_expense_ids(),
        vec![expense_id],
        "Arpit's expense must be deleted, exactly once"
    );
    assert_eq!(fx.stub.created_count(), 1);
    assert_eq!(splitpro.created_count(), 0, "Nikil is new there: ask first");
    service.send_split(transaction).await.unwrap();
    assert_eq!(splitpro.created_count(), 1, "Nikil gets his own expense");
    let records = sync_records(&fx, transaction);
    assert!(
        records
            .iter()
            .any(|r| r.split_provider_id == splitpro_id && r.sync_status == "synced"),
        "{:?}",
        records
    );

    // A later edit neither deletes again nor creates again.
    service.sync_on_update(transaction).await.unwrap();
    assert_eq!(fx.stub.deleted_expense_ids().len(), 1);
    assert_eq!(splitpro.created_count(), 1);
}

// ============================================================================
// #92: an edit never pushes a row whose create deliberately did not
// ============================================================================

/// The #92 incident: a row the old Settle up recorded was never pushed, and a
/// category-only edit of it then created a phantom expense on the provider. Settle up is
/// gone (#347); its rows are still there.
#[tokio::test]
async fn test_editing_a_settlement_does_not_push_it() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let person = fx.person_ids[0];
    let settlement: Uuid = {
        let mut conn = fx.pool.get().unwrap();
        let row = TransactionFactory::new(fx.user_id, fx.account_id)
            .title("Debt settlement with a friend")
            .amount("10.00")
            .build(&mut conn);
        diesel::insert_into(transaction_splits::table)
            .values(&NewTransactionSplit {
                transaction_id: row.id,
                person_id: person,
                amount: BigDecimal::from(-10),
                sync_skipped: true,
            })
            .execute(&mut conn)
            .unwrap();
        row.id
    };

    // Category-only edit, then what the PUT handler runs after it.
    let request: master_of_coin_backend::models::UpdateTransactionRequest =
        serde_json::from_value(json!({ "category_id": fx.category_id })).unwrap();
    transaction_service::update_transaction(&fx.pool, settlement, fx.user_id, request)
        .await
        .unwrap();
    let result = fx.service.sync_on_update(settlement).await.unwrap();

    assert_eq!(result["status"], "sync_skipped");
    assert_eq!(
        fx.stub.created_count(),
        0,
        "Editing a settlement must not create an expense"
    );
    assert!(fx.stub.updated_expense_ids().is_empty());
    assert!(sync_records(&fx, settlement).is_empty());
}

/// A create with `skip_split_sync` stays un-pushed across edits, including an edit that
/// adds a person: the new row inherits the flag rather than reopening the push.
#[tokio::test]
async fn test_a_skip_sync_transaction_stays_unpushed_when_edited() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let request: master_of_coin_backend::models::CreateTransactionRequest =
        serde_json::from_value(json!({
            "account_id": fx.account_id,
            "category_id": fx.category_id,
            "title": "Settled offline",
            "amount": -90.00,
            "date": "2026-12-01T12:00:00Z",
            "skip_split_sync": true,
            "splits": [{ "person_id": fx.person_ids[0], "amount": 30.00 }],
        }))
        .unwrap();
    let created = transaction_service::create_transaction(&fx.pool, fx.user_id, request)
        .await
        .unwrap();

    put_splits(
        &fx,
        created.id,
        json!([
            { "person_id": fx.person_ids[0], "amount": "30.00" },
            { "person_id": fx.person_ids[1], "amount": "30.00" },
        ]),
    )
    .await
    .unwrap();
    fx.service.sync_on_update(created.id).await.unwrap();

    assert_eq!(fx.stub.created_count(), 0, "No edit may push it");
    let flags: Vec<bool> = {
        let mut conn = fx.pool.get().unwrap();
        transaction_splits::table
            .filter(transaction_splits::transaction_id.eq(created.id))
            .select(transaction_splits::sync_skipped)
            .load(&mut conn)
            .unwrap()
    };
    assert_eq!(flags, vec![true, true]);
}

/// Once the owner has synced a skip-sync transaction by hand, edits keep that expense
/// up to date like any other linked transaction.
#[tokio::test]
async fn test_a_skip_sync_transaction_synced_by_hand_is_updated_on_edit() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let request: master_of_coin_backend::models::CreateTransactionRequest =
        serde_json::from_value(json!({
            "account_id": fx.account_id,
            "category_id": fx.category_id,
            "title": "Synced later",
            "amount": -80.00,
            "date": "2026-12-01T12:00:00Z",
            "skip_split_sync": true,
            "splits": [{ "person_id": fx.person_ids[0], "amount": 40.00 }],
        }))
        .unwrap();
    let created = transaction_service::create_transaction(&fx.pool, fx.user_id, request)
        .await
        .unwrap();
    fx.service.send_split(created.id).await.unwrap();
    let expense_id = fx.linked_expense_id(created.id).expect("linked by hand");

    put_splits(
        &fx,
        created.id,
        json!([{ "person_id": fx.person_ids[0], "amount": "20.00" }]),
    )
    .await
    .unwrap();
    fx.service.sync_on_update(created.id).await.unwrap();

    assert_eq!(fx.stub.created_count(), 1);
    assert_eq!(fx.stub.updated_expense_ids(), vec![expense_id]);
}

// ============================================================================
// #117: the carry-forward anchors an expense on a row of ITS provider
// ============================================================================

/// Add a person mapped to a second provider (SplitPro) only. Returns the person id.
fn add_splitpro_person(fx: &GroupFixture, name: &str) -> Uuid {
    let mut conn = fx.pool.get().unwrap();
    let encrypted = encryption::encrypt_credentials(&json!({
        "base_url": "http://splitpro.test:3002/",
        "splitpro_user_id": 900001,
        "splitpro_user_name": "Group Payer",
        "api_key": "stub-token",
    }))
    .unwrap();
    let provider = diesel::insert_into(split_providers::table)
        .values(&NewSplitProvider {
            user_id: fx.user_id,
            provider_type: SplitProviderType::SplitPro,
            credentials: json!({"encrypted": encrypted}),
            is_active: true,
        })
        .get_result::<SplitProvider>(&mut conn)
        .unwrap();
    let person = PersonFactory::new(fx.user_id).name(name).build(&mut conn);
    diesel::insert_into(person_split_configs::table)
        .values(&NewPersonSplitConfig {
            person_id: person.id,
            split_provider_id: provider.id,
            external_user_id: format!("sp-{}", name.to_lowercase()),
        })
        .execute(&mut conn)
        .unwrap();
    person.id
}

/// The split row a person holds on a transaction.
fn split_id_for(fx: &GroupFixture, transaction_id: Uuid, person_id: Uuid) -> Uuid {
    let mut conn = fx.pool.get().unwrap();
    transaction_splits::table
        .filter(transaction_splits::transaction_id.eq(transaction_id))
        .filter(transaction_splits::person_id.eq(person_id))
        .select(transaction_splits::id)
        .first(&mut conn)
        .unwrap()
}

/// The #117 repro. A Splitwise expense names Arpit. The edit drops Arpit and splits with
/// Nikil (SplitPro only) and Bhavna (Splitwise), Nikil listed FIRST, with no group (an
/// unmapped group takes the same path: the multi-provider refusal only fires for a
/// mapped one). The old `result_splits.first()` re-anchored the Splitwise expense on
/// Nikil's row, which is never in the Splitwise push bucket, so the expense was never
/// updated again and kept billing Arpit. The anchor must be Bhavna's row.
#[tokio::test]
async fn test_carry_forward_anchors_the_expense_on_a_row_of_its_own_provider() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let (arpit, bhavna) = (fx.person_ids[0], fx.person_ids[1]);
    let nikil = add_splitpro_person(&fx, "Nikil");

    let transaction = fx.add_transaction_with_group(
        "Arpit dinner",
        "-600.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit],
    );
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).expect("linked");

    put_splits(
        &fx,
        transaction,
        json!([
            { "person_id": nikil, "amount": "200.00" },
            { "person_id": bhavna, "amount": "200.00" },
        ]),
    )
    .await
    .expect("A multi-provider edit with no group must be allowed");

    // The pointer sits on Bhavna's row, the only surviving Splitwise row.
    let bhavna_record = SplitSyncRecordRepository::find_by_split_and_provider(
        &fx.pool,
        split_id_for(&fx, transaction, bhavna),
        fx.provider_id,
    )
    .unwrap()
    .expect("the Splitwise expense must be carried onto Bhavna's row");
    assert_eq!(bhavna_record.external_expense_id, Some(expense_id.clone()));
    assert!(
        SplitSyncRecordRepository::find_by_split_and_provider(
            &fx.pool,
            split_id_for(&fx, transaction, nikil),
            fx.provider_id,
        )
        .unwrap()
        .is_none(),
        "Nikil maps to SplitPro only; a Splitwise record on his row is never pushed"
    );
    // The row that holds it is in the Splitwise push bucket: its person maps there.
    let bhavna_provider = {
        let mut conn = fx.pool.get().unwrap();
        person_split_configs::table
            .filter(person_split_configs::person_id.eq(bhavna))
            .select(person_split_configs::split_provider_id)
            .first::<Uuid>(&mut conn)
            .unwrap()
    };
    assert_eq!(bhavna_provider, fx.provider_id);
    assert_eq!(
        sync_records(&fx, transaction)
            .iter()
            .filter(|r| r.external_expense_id.as_deref() == Some(expense_id.as_str()))
            .count(),
        1,
        "exactly one record keeps pointing at the expense"
    );
}

/// The second half of #117. The surviving row already holds a Splitwise record with NO
/// expense id (what a failed push leaves). The carry-forward used a plain INSERT against
/// `UNIQUE(transaction_split_id, split_provider_id)`, so dropping a person turned into a
/// 409 and rolled the whole edit back. It must take over that record instead.
#[tokio::test]
async fn test_carry_forward_takes_over_a_record_with_no_expense_id() {
    use master_of_coin_backend::schema::split_sync_records;
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let (arpit, bhavna) = (fx.person_ids[0], fx.person_ids[1]);

    let transaction = fx.add_transaction_with_group(
        "Shared taxi",
        "-90.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit, bhavna],
    );
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).expect("linked");

    // Bhavna's record loses its expense id, as a failed push would leave it.
    let bhavna_split = split_id_for(&fx, transaction, bhavna);
    {
        let mut conn = fx.pool.get().unwrap();
        let cleared = diesel::update(
            split_sync_records::table
                .filter(split_sync_records::transaction_split_id.eq(bhavna_split))
                .filter(split_sync_records::split_provider_id.eq(fx.provider_id)),
        )
        .set((
            split_sync_records::external_expense_id.eq(None::<String>),
            split_sync_records::sync_status.eq("failed"),
        ))
        .execute(&mut conn)
        .unwrap();
        assert_eq!(
            cleared, 1,
            "Bhavna's row must hold a Splitwise record to clear"
        );
    }

    put_splits(
        &fx,
        transaction,
        json!([{ "person_id": bhavna, "amount": "45.00" }]),
    )
    .await
    .expect("Dropping Arpit must not conflict with Bhavna's empty record");

    let record = SplitSyncRecordRepository::find_by_split_and_provider(
        &fx.pool,
        bhavna_split,
        fx.provider_id,
    )
    .unwrap()
    .expect("Bhavna's row keeps exactly one Splitwise record");
    assert_eq!(record.external_expense_id, Some(expense_id.clone()));

    fx.service.sync_on_update(transaction).await.unwrap();

    assert_eq!(fx.stub.created_count(), 1, "no second expense");
    assert_eq!(fx.stub.updated_expense_ids(), vec![expense_id.clone()]);
    assert!(fx.stub.deleted_expense_ids().is_empty());
    let users = expense_user_ids(&fx.stub, &expense_id);
    assert!(!users.contains(&fx.member_external_ids[0]), "{:?}", users);
    assert!(users.contains(&fx.member_external_ids[1]), "{:?}", users);
}

// ============================================================================
// #153: a transaction split across two providers pushes to BOTH
// ============================================================================

/// Add Nikil on a second provider (SplitPro) only, and a service wired to the
/// fixture's Splitwise stub AND a SplitPro stub.
/// Returns (service, SplitPro stub, SplitPro provider id, Nikil).
fn with_splitpro_nikil(
    fx: &GroupFixture,
) -> (SplitSyncService, Arc<StubSplitProvider>, Uuid, Uuid) {
    let nikil = add_splitpro_person(fx, "Nikil");
    let splitpro_id = {
        let mut conn = fx.pool.get().unwrap();
        person_split_configs::table
            .filter(person_split_configs::person_id.eq(nikil))
            .select(person_split_configs::split_provider_id)
            .first::<Uuid>(&mut conn)
            .unwrap()
    };
    let splitpro = Arc::new(StubSplitProvider::new(SplitProviderType::SplitPro));
    let mut providers: HashMap<SplitProviderType, Arc<dyn SplitProviderImpl>> = HashMap::new();
    providers.insert(SplitProviderType::Splitwise, fx.stub.clone());
    providers.insert(SplitProviderType::SplitPro, splitpro.clone());
    let service = SplitSyncService::with_providers(fx.pool.clone(), providers);
    (service, splitpro, splitpro_id, nikil)
}

/// The record a person's row on a transaction holds for a provider.
fn record_for(
    fx: &GroupFixture,
    transaction_id: Uuid,
    person_id: Uuid,
    provider_id: Uuid,
) -> Option<SplitSyncRecord> {
    SplitSyncRecordRepository::find_by_split_and_provider(
        &fx.pool,
        split_id_for(fx, transaction_id, person_id),
        provider_id,
    )
    .unwrap()
}

/// What an expense on a stub says a user owes.
fn owed_share(stub: &StubSplitProvider, expense_id: &str, external_user_id: &str) -> BigDecimal {
    let expense = stub
        .expenses()
        .into_iter()
        .find(|e| e.external_expense_id == expense_id)
        .expect("the expense must exist on the stub");
    let user = expense
        .users
        .into_iter()
        .find(|u| u.external_user_id == external_user_id)
        .unwrap_or_else(|| panic!("{} must be on expense {}", external_user_id, expense_id));
    BigDecimal::from_str(&user.owed_share).unwrap()
}

/// Syncing a transaction split with Arpit (Splitwise) and Nikil (SplitPro) creates an
/// expense on EACH provider. It used to sync only whichever provider bucket a
/// `HashMap` yielded first, so the other person was never billed.
#[tokio::test]
async fn test_sync_creates_an_expense_on_every_provider() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];
    let (service, splitpro, splitpro_id, nikil) = with_splitpro_nikil(&fx);
    let transaction = fx.add_transaction_with_group(
        "Two-provider dinner",
        "-153.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit, nikil],
    );

    service.send_split(transaction).await.unwrap();

    assert_eq!(fx.stub.created_count(), 1, "Arpit's Splitwise expense");
    assert_eq!(splitpro.created_count(), 1, "Nikil's SplitPro expense");
    let arpit_record = record_for(&fx, transaction, arpit, fx.provider_id).expect("Splitwise");
    let nikil_record = record_for(&fx, transaction, nikil, splitpro_id).expect("SplitPro");
    assert_eq!(arpit_record.sync_status, "synced");
    assert_eq!(nikil_record.sync_status, "synced");
    let splitwise_expense = arpit_record.external_expense_id.unwrap();
    let splitpro_expense = nikil_record.external_expense_id.unwrap();
    assert_eq!(
        owed_share(&fx.stub, &splitwise_expense, &fx.member_external_ids[0]),
        BigDecimal::from_str("51.00").unwrap()
    );
    assert_eq!(
        owed_share(&splitpro, &splitpro_expense, "sp-nikil"),
        BigDecimal::from_str("51.00").unwrap()
    );

    // A second sync finds both expenses in sync and creates nothing.
    let again = service.send_split(transaction).await.unwrap();
    assert_eq!(again["status"], "synced", "{}", again);
    assert_eq!(
        again["providers"].as_array().map(Vec::len),
        Some(2),
        "{}",
        again
    );
    assert_eq!(fx.stub.created_count(), 1);
    assert_eq!(splitpro.created_count(), 1);
}

/// The #153 repro. A Splitwise expense X names Arpit; the edit splits with Nikil
/// (SplitPro only) and Bhavna (Splitwise), no group. The carry-forward moves X onto
/// Bhavna's row (#117), and then the push must BOTH update X to bill Bhavna instead of
/// Arpit AND create Nikil's SplitPro expense. Only one of the two used to happen.
#[tokio::test]
async fn test_an_edit_across_providers_updates_one_expense_and_creates_the_other() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let (arpit, bhavna) = (fx.person_ids[0], fx.person_ids[1]);
    let (service, splitpro, splitpro_id, nikil) = with_splitpro_nikil(&fx);
    let transaction = fx.add_transaction_with_group(
        "Arpit dinner",
        "-600.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit],
    );
    service.send_split(transaction).await.unwrap();
    let expense_x = fx.linked_expense_id(transaction).expect("linked");

    put_splits(
        &fx,
        transaction,
        json!([
            { "person_id": nikil, "amount": "200.00" },
            { "person_id": bhavna, "amount": "200.00" },
        ]),
    )
    .await
    .expect("A multi-provider edit with no group must be allowed");
    service.sync_on_update(transaction).await.unwrap();
    assert_eq!(splitpro.created_count(), 0, "Nikil is new there: ask first");
    service.send_split(transaction).await.unwrap();

    assert_eq!(
        fx.stub.updated_expense_ids(),
        vec![expense_x.clone()],
        "Splitwise expense X must be updated"
    );
    assert_eq!(fx.stub.created_count(), 1, "no second Splitwise expense");
    let users = expense_user_ids(&fx.stub, &expense_x);
    assert!(
        !users.contains(&fx.member_external_ids[0]),
        "Arpit is off X: {:?}",
        users
    );
    assert!(
        users.contains(&fx.member_external_ids[1]),
        "Bhavna is on X: {:?}",
        users
    );
    assert_eq!(
        splitpro.created_count(),
        1,
        "Nikil's SplitPro expense is created"
    );
    let nikil_record = record_for(&fx, transaction, nikil, splitpro_id).expect("SplitPro");
    assert_eq!(nikil_record.sync_status, "synced");
    let splitpro_expense = nikil_record.external_expense_id.expect("linked");

    // The next edit updates BOTH expenses and creates nothing.
    put_splits(
        &fx,
        transaction,
        json!([
            { "person_id": nikil, "amount": "250.00" },
            { "person_id": bhavna, "amount": "250.00" },
        ]),
    )
    .await
    .unwrap();
    service.sync_on_update(transaction).await.unwrap();

    assert_eq!(
        fx.stub.updated_expense_ids(),
        vec![expense_x.clone(), expense_x.clone()]
    );
    assert_eq!(
        splitpro.updated_expense_ids(),
        vec![splitpro_expense.clone()]
    );
    assert_eq!(fx.stub.created_count(), 1);
    assert_eq!(splitpro.created_count(), 1);
    assert_eq!(
        owed_share(&fx.stub, &expense_x, &fx.member_external_ids[1]),
        BigDecimal::from_str("250.00").unwrap()
    );
    assert_eq!(
        owed_share(&splitpro, &splitpro_expense, "sp-nikil"),
        BigDecimal::from_str("250.00").unwrap()
    );
}

/// Resolving a mismatch acts on the provider of the expense it names, never on
/// whichever bucket comes first, and an expense this transaction is not linked to is
/// refused rather than pushed somewhere else.
#[tokio::test]
async fn test_resolving_a_mismatch_pushes_to_the_named_expense_provider() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];
    let (service, splitpro, splitpro_id, nikil) = with_splitpro_nikil(&fx);
    // Each stub numbers its expenses from 1, so spend one Splitwise id first: the two
    // providers' expenses then carry different ids, as they would in real life.
    let warm_up = fx.add_transaction_with_group(
        "Warm-up",
        "-11.00",
        "2026-11-30T12:00:00Z",
        None,
        &[fx.person_ids[2]],
    );
    service.send_split(warm_up).await.unwrap();
    let transaction = fx.add_transaction_with_group(
        "Two-provider taxi",
        "-306.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit, nikil],
    );
    service.send_split(transaction).await.unwrap();
    let splitwise_expense = record_for(&fx, transaction, arpit, fx.provider_id)
        .and_then(|r| r.external_expense_id)
        .expect("Splitwise expense");
    let splitpro_expense = record_for(&fx, transaction, nikil, splitpro_id)
        .and_then(|r| r.external_expense_id)
        .expect("SplitPro expense");
    assert_ne!(splitwise_expense, splitpro_expense);

    // Several rounds, so an arbitrary provider pick cannot pass by luck.
    for round in 1..=3 {
        service
            .resolve_mismatch(transaction, &splitpro_expense, "push")
            .await
            .unwrap();
        assert_eq!(splitpro.updated_expense_ids().len(), round);
        assert_eq!(fx.stub.updated_expense_ids().len(), round - 1);

        service
            .resolve_mismatch(transaction, &splitwise_expense, "push")
            .await
            .unwrap();
        assert_eq!(fx.stub.updated_expense_ids().len(), round);
        assert_eq!(splitpro.updated_expense_ids().len(), round);
    }
    assert!(
        fx.stub
            .updated_expense_ids()
            .iter()
            .all(|id| *id == splitwise_expense)
    );
    assert!(
        splitpro
            .updated_expense_ids()
            .iter()
            .all(|id| *id == splitpro_expense)
    );

    // An id this transaction is not linked to is refused, not pushed somewhere.
    let refused = service
        .resolve_mismatch(transaction, "not-linked-153", "push")
        .await;
    assert!(refused.is_err(), "{:?}", refused);
    assert_eq!(fx.stub.updated_expense_ids().len(), 3);
    assert_eq!(splitpro.updated_expense_ids().len(), 3);
}

/// Expense ids are only unique per provider. When both providers' expenses carry the
/// SAME id, a push updates both (each with its own rows) and a pull, which cannot
/// know which one was meant, is refused instead of overwriting local amounts.
#[tokio::test]
async fn test_an_expense_id_on_both_providers_pushes_both_and_refuses_a_pull() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];
    let (service, splitpro, splitpro_id, nikil) = with_splitpro_nikil(&fx);
    let transaction = fx.add_transaction_with_group(
        "Same-id lunch",
        "-90.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit, nikil],
    );
    service.send_split(transaction).await.unwrap();
    let splitwise_expense = record_for(&fx, transaction, arpit, fx.provider_id)
        .and_then(|r| r.external_expense_id)
        .expect("Splitwise expense");
    let splitpro_expense = record_for(&fx, transaction, nikil, splitpro_id)
        .and_then(|r| r.external_expense_id)
        .expect("SplitPro expense");
    assert_eq!(splitwise_expense, splitpro_expense, "both stubs start at 1");

    service
        .resolve_mismatch(transaction, &splitwise_expense, "push")
        .await
        .unwrap();
    assert_eq!(
        fx.stub.updated_expense_ids(),
        vec![splitwise_expense.clone()]
    );
    assert_eq!(
        splitpro.updated_expense_ids(),
        vec![splitpro_expense.clone()]
    );

    let pulled = service
        .resolve_mismatch(transaction, &splitwise_expense, "pull")
        .await;
    assert!(
        matches!(
            pulled,
            Err(master_of_coin_backend::errors::ApiError::Conflict(_))
        ),
        "{:?}",
        pulled
    );
}

/// A bulk push of a transaction whose expenses disagree with MOC on BOTH providers
/// overwrites both. It used to resolve only the one mismatch the response named.
#[tokio::test]
async fn test_bulk_push_resolves_a_mismatch_on_every_provider() {
    use master_of_coin_backend::models::bulk_sync::{SyncAction, SyncItem};
    use master_of_coin_backend::services::bulk_sync_service;
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];
    let (service, splitpro, splitpro_id, nikil) = with_splitpro_nikil(&fx);
    // Spend one Splitwise id so the two providers' expense ids differ.
    let warm_up = fx.add_transaction_with_group(
        "Warm-up",
        "-11.00",
        "2026-11-30T12:00:00Z",
        None,
        &[fx.person_ids[2]],
    );
    service.send_split(warm_up).await.unwrap();
    let transaction = fx.add_transaction_with_group(
        "Two-provider bulk",
        "-120.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit, nikil],
    );
    service.send_split(transaction).await.unwrap();
    let splitwise_expense = record_for(&fx, transaction, arpit, fx.provider_id)
        .and_then(|r| r.external_expense_id)
        .expect("Splitwise expense");
    let splitpro_expense = record_for(&fx, transaction, nikil, splitpro_id)
        .and_then(|r| r.external_expense_id)
        .expect("SplitPro expense");
    assert_ne!(splitwise_expense, splitpro_expense);

    // Both shares change locally, so both providers' expenses now disagree.
    {
        let mut conn = fx.pool.get().unwrap();
        diesel::update(
            transaction_splits::table.filter(transaction_splits::transaction_id.eq(transaction)),
        )
        .set(transaction_splits::amount.eq(BigDecimal::from_str("45.00").unwrap()))
        .execute(&mut conn)
        .unwrap();
    }
    let report = bulk_sync_service::execute_bulk_sync(
        &service,
        &fx.pool,
        fx.user_id,
        vec![SyncItem {
            action: SyncAction::Push,
            transaction_id: Some(transaction),
            external_expense_id: None,
            provider_type: None,
        }],
    )
    .await;

    assert_eq!(report.summary.succeeded, 1, "{:?}", report.items);
    assert_eq!(
        fx.stub.updated_expense_ids(),
        vec![splitwise_expense.clone()]
    );
    assert_eq!(
        splitpro.updated_expense_ids(),
        vec![splitpro_expense.clone()]
    );
    assert_eq!(
        owed_share(&fx.stub, &splitwise_expense, &fx.member_external_ids[0]),
        BigDecimal::from_str("45.00").unwrap()
    );
    assert_eq!(
        owed_share(&splitpro, &splitpro_expense, "sp-nikil"),
        BigDecimal::from_str("45.00").unwrap()
    );
}

/// Retrying a failed record that still links a live expense re-pushes INTO that
/// expense. It used to call `create_expense`, leaving a second expense next to it.
#[tokio::test]
async fn test_retrying_a_linked_record_updates_its_expense_instead_of_creating_another() {
    use master_of_coin_backend::schema::split_sync_records;
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];
    let transaction = fx.add_transaction_with_group(
        "Retry dinner",
        "-153.53",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit],
    );
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).expect("linked");

    // The record fails the way a failed edit push leaves it: still linked.
    let record = record_for(&fx, transaction, arpit, fx.provider_id).expect("record");
    {
        let mut conn = fx.pool.get().unwrap();
        diesel::update(split_sync_records::table.find(record.id))
            .set((
                split_sync_records::sync_status.eq("failed"),
                split_sync_records::last_error.eq(Some("provider is down")),
            ))
            .execute(&mut conn)
            .unwrap();
    }

    let retried = fx.service.retry_failed_sync(record.id).await.unwrap();

    assert_eq!(
        fx.stub.created_count(),
        1,
        "the retry must not create a second expense"
    );
    assert_eq!(fx.stub.updated_expense_ids(), vec![expense_id.clone()]);
    assert_eq!(retried.sync_status, "synced");
    assert_eq!(retried.external_expense_id, Some(expense_id));
    assert_eq!(
        retried.last_error, None,
        "a successful re-push clears the old failure reason (#146)"
    );
}

// ============================================================================
// #178: sync status names the record's own provider and links to its own expense
// ============================================================================

/// GET /splits/:id/sync-status for a person's row, which must hold exactly one record.
async fn sync_status_via_api(
    fx: &GroupFixture,
    service: &SplitSyncService,
    split_id: Uuid,
) -> serde_json::Value {
    let server = create_test_server_with_split_sync(service.clone()).await;
    let response = get_authenticated(
        &server,
        &format!("/api/v1/splits/{}/sync-status", split_id),
        &fixture_token(fx),
    )
    .await;
    assert_status(&response, 200);
    let mut statuses: Vec<serde_json::Value> = extract_json(response);
    assert_eq!(statuses.len(), 1, "{:?}", statuses);
    statuses.remove(0)
}

/// A server whose SplitPro links use `public_url` (#212).
async fn server_with_splitpro_public_url(
    service: &SplitSyncService,
    public_url: &str,
) -> axum_test::TestServer {
    create_test_server_with_state(|state| {
        state.split_sync = Some(service.clone());
        state.config.splitpro_public_url = Some(public_url.to_string());
    })
    .await
}

/// Every record used to be reported as Splitwise and linked to splitwise.com, so a
/// SplitPro split opened a stranger's Splitwise expense, or none at all.
#[tokio::test]
async fn test_sync_status_names_each_records_provider_and_link() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];
    let (service, _splitpro, splitpro_id, nikil) = with_splitpro_nikil(&fx);
    let transaction = fx.add_transaction_with_group(
        "Two-provider links",
        "-178.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit, nikil],
    );
    service.send_split(transaction).await.unwrap();

    let status = sync_status_via_api(&fx, &service, split_id_for(&fx, transaction, arpit)).await;
    let expense = status["external_expense_id"].as_str().expect("linked");
    assert_eq!(status["split_provider_id"], json!(fx.provider_id));
    assert_eq!(status["provider_type"], "splitwise");
    assert_eq!(
        status["external_url"],
        format!("https://www.splitwise.com/expenses/{}", expense)
    );

    let status = sync_status_via_api(&fx, &service, split_id_for(&fx, transaction, nikil)).await;
    let expense = status["external_expense_id"].as_str().expect("linked");
    assert_eq!(status["split_provider_id"], json!(splitpro_id));
    assert_eq!(status["provider_type"], "splitpro");
    assert_eq!(
        status["external_url"],
        format!("http://splitpro.test:3002/expenses/{}", expense)
    );
}

/// POST /splits/:id/retry-sync answers with the same shape, and had the same bug.
#[tokio::test]
async fn test_retry_sync_answers_with_the_records_provider_and_link() {
    use master_of_coin_backend::schema::split_sync_records;
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let (service, _splitpro, splitpro_id, nikil) = with_splitpro_nikil(&fx);
    let transaction = fx.add_transaction_with_group(
        "SplitPro retry link",
        "-178.50",
        "2026-12-01T12:00:00Z",
        None,
        &[nikil],
    );
    service.send_split(transaction).await.unwrap();
    let record = record_for(&fx, transaction, nikil, splitpro_id).expect("record");
    {
        let mut conn = fx.pool.get().unwrap();
        diesel::update(split_sync_records::table.find(record.id))
            .set(split_sync_records::sync_status.eq("failed"))
            .execute(&mut conn)
            .unwrap();
    }

    let server = create_test_server_with_split_sync(service).await;
    let response = post_authenticated(
        &server,
        &format!("/api/v1/splits/{}/retry-sync", record.id),
        &fixture_token(&fx),
        &json!({}),
    )
    .await;
    assert_status(&response, 200);
    let retried: serde_json::Value = extract_json(response);

    assert_eq!(retried["sync_status"], "synced");
    assert_eq!(retried["provider_type"], "splitpro");
    assert_eq!(
        retried["external_url"],
        format!(
            "http://splitpro.test:3002/expenses/{}",
            record.external_expense_id.expect("linked")
        )
    );
}

/// With no readable SplitPro address there is no link, and never a guessed one. The
/// status itself still loads.
#[tokio::test]
async fn test_sync_status_has_no_link_when_the_splitpro_address_is_unknown() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let (service, _splitpro, splitpro_id, nikil) = with_splitpro_nikil(&fx);
    let transaction = fx.add_transaction_with_group(
        "SplitPro without an address",
        "-178.75",
        "2026-12-01T12:00:00Z",
        None,
        &[nikil],
    );
    service.send_split(transaction).await.unwrap();
    let split_id = split_id_for(&fx, transaction, nikil);

    let no_address = encryption::encrypt_credentials(&json!({"splitpro_user_id": 900001})).unwrap();
    for credentials in [
        json!({"encrypted": no_address}),
        json!({"encrypted": "not decryptable"}),
        json!({}),
    ] {
        {
            let mut conn = fx.pool.get().unwrap();
            diesel::update(split_providers::table.find(splitpro_id))
                .set(split_providers::credentials.eq(&credentials))
                .execute(&mut conn)
                .unwrap();
        }
        let status = sync_status_via_api(&fx, &service, split_id).await;
        assert_eq!(status["sync_status"], "synced", "{}", credentials);
        assert_eq!(status["provider_type"], "splitpro", "{}", credentials);
        assert!(status["external_expense_id"].is_string());
        assert!(status["external_url"].is_null(), "{}", status);
    }
}

/// The address the server calls SplitPro on is often a Docker name no browser can open,
/// so with a public address both endpoints link there. The stored one stays for API calls,
/// and Splitwise links don't change (#212).
#[tokio::test]
async fn test_splitpro_links_use_the_public_address() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];
    let (service, _splitpro, splitpro_id, nikil) = with_splitpro_nikil(&fx);
    let transaction = fx.add_transaction_with_group(
        "SplitPro public link",
        "-212.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit, nikil],
    );
    service.send_split(transaction).await.unwrap();
    let server = server_with_splitpro_public_url(&service, "https://split.example.com").await;
    let token = fixture_token(&fx);
    let record = record_for(&fx, transaction, nikil, splitpro_id).expect("record");
    let splitpro_link = format!(
        "https://split.example.com/expenses/{}",
        record.external_expense_id.as_deref().expect("linked")
    );
    let splitwise_link = format!(
        "https://www.splitwise.com/expenses/{}",
        record_for(&fx, transaction, arpit, fx.provider_id)
            .and_then(|r| r.external_expense_id)
            .expect("linked")
    );

    for (person, link) in [(nikil, &splitpro_link), (arpit, &splitwise_link)] {
        let split_id = split_id_for(&fx, transaction, person);
        let path = format!("/api/v1/splits/{}/sync-status", split_id);
        let response = get_authenticated(&server, &path, &token).await;
        assert_status(&response, 200);
        let statuses: Vec<serde_json::Value> = extract_json(response);
        assert_eq!(statuses.len(), 1, "{:?}", statuses);
        assert_eq!(statuses[0]["external_url"], json!(link));
    }

    let path = format!("/api/v1/splits/{}/retry-sync", record.id);
    let response = post_authenticated(&server, &path, &token, &json!({})).await;
    assert_status(&response, 200);
    let retried: serde_json::Value = extract_json(response);
    assert_eq!(retried["external_url"], json!(splitpro_link));

    let mut conn = fx.pool.get().unwrap();
    let credentials: serde_json::Value = split_providers::table
        .find(splitpro_id)
        .select(split_providers::credentials)
        .first(&mut conn)
        .unwrap();
    let stored =
        encryption::decrypt_credentials(credentials["encrypted"].as_str().unwrap()).unwrap();
    assert_eq!(stored["base_url"], "http://splitpro.test:3002/");
}

/// Blank is what docker-compose passes for an undefined variable, and an address without
/// http(s) would open as a page of this app, so both count as unset (#212).
#[test]
fn test_splitpro_public_url_accepts_only_web_addresses() {
    use master_of_coin_backend::config::parse_public_url;

    for (raw, expected) in [
        ("https://split.example.com", "https://split.example.com"),
        (" https://split.example.com/ ", "https://split.example.com"),
        ("http://192.0.2.10:3000", "http://192.0.2.10:3000"),
        ("https://example.com/split/", "https://example.com/split"),
    ] {
        assert_eq!(parse_public_url(raw).as_deref(), Some(expected), "{raw:?}");
    }
    for raw in [
        "",
        "  ",
        "/",
        "https://",
        "split.example.com",
        "split.example.com:3000",
        "javascript:alert(1)",
    ] {
        assert_eq!(parse_public_url(raw), None, "{raw:?}");
    }
}

// ============================================================================
// #211: the sync endpoints only serve the owner of the split
// ============================================================================

/// Every write a stub has received: creates, updates, deletes and undeletes.
fn provider_writes(stub: &StubSplitProvider) -> [usize; 4] {
    [
        stub.created_count(),
        stub.updated_expense_ids().len(),
        stub.deleted_expense_ids().len(),
        stub.undeleted_expense_ids().len(),
    ]
}

/// Every sync endpoint answers a stranger exactly as it answers an unknown id, and nothing
/// reaches the provider or changes in the database.
#[tokio::test]
async fn test_sync_endpoints_treat_another_users_split_as_unknown() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];
    let transaction = fx.add_transaction_with_group(
        "Not yours",
        "-211.00",
        "2026-12-01T12:00:00Z",
        None,
        &[arpit],
    );
    fx.service.send_split(transaction).await.unwrap();
    let split = split_id_for(&fx, transaction, arpit);
    let record = record_for(&fx, transaction, arpit, fx.provider_id).expect("record");
    let expense = record.external_expense_id.clone().expect("linked");
    // Different local numbers, so a push or a pull that got through would show.
    {
        let mut conn = fx.pool.get().unwrap();
        diesel::update(transaction_splits::table.find(split))
            .set(transaction_splits::amount.eq(BigDecimal::from_str("12.34").unwrap()))
            .execute(&mut conn)
            .unwrap();
    }

    let server = create_test_server_with_split_sync(fx.service.clone()).await;
    let suffix = format!("s211_{}", Uuid::new_v4().simple());
    let stranger = register_unique_test_user(&server, &suffix).await.token;
    let writes_before = provider_writes(&fx.stub);

    let unknown = Uuid::new_v4();
    let sync_status = |id: Uuid| format!("/api/v1/splits/{}/sync-status", id);
    let theirs = get_authenticated(&server, &sync_status(split), &stranger).await;
    let missing = get_authenticated(&server, &sync_status(unknown), &stranger).await;
    assert_status(&theirs, 200);
    assert_eq!(theirs.text(), "[]");
    assert_eq!(missing.status_code(), theirs.status_code());
    assert_eq!(missing.text(), theirs.text());

    let resolve = |action: &str| json!({"external_expense_id": expense, "action": action});
    for (resource, id, endpoint, body) in [
        ("splits", record.id, "retry-sync", json!({})),
        ("transactions", transaction, "sync-split", json!({})),
        (
            "transactions",
            transaction,
            "resolve-split-mismatch",
            resolve("push"),
        ),
        (
            "transactions",
            transaction,
            "resolve-split-mismatch",
            resolve("pull"),
        ),
    ] {
        let path = |id: Uuid| format!("/api/v1/{}/{}/{}", resource, id, endpoint);
        let theirs = post_authenticated(&server, &path(id), &stranger, &body).await;
        let missing = post_authenticated(&server, &path(unknown), &stranger, &body).await;
        assert_eq!(theirs.status_code().as_u16(), 404, "{} {}", endpoint, body);
        assert_eq!(missing.status_code(), theirs.status_code(), "{}", endpoint);
        assert_eq!(missing.text(), theirs.text(), "{}", endpoint);
    }

    assert_eq!(provider_writes(&fx.stub), writes_before);
    let after = record_for(&fx, transaction, arpit, fx.provider_id).expect("record");
    assert_eq!(
        after.updated_at, record.updated_at,
        "the record is untouched"
    );
    let mut conn = fx.pool.get().unwrap();
    let amount: BigDecimal = transaction_splits::table
        .find(split)
        .select(transaction_splits::amount)
        .first(&mut conn)
        .unwrap();
    assert_eq!(amount, BigDecimal::from_str("12.34").unwrap());
    drop(conn);

    // The same requests still work for the owner.
    let owner = fixture_token(&fx);
    let path = |endpoint: &str| format!("/api/v1/transactions/{}/{}", transaction, endpoint);
    let synced = post_authenticated(&server, &path("sync-split"), &owner, &json!({})).await;
    assert_status(&synced, 200);
    let resolve_path = path("resolve-split-mismatch");
    let pushed = post_authenticated(&server, &resolve_path, &owner, &resolve("push")).await;
    assert_status(&pushed, 200);
    assert_eq!(fx.stub.updated_expense_ids(), vec![expense.clone()]);
}

/// A released record (#109) has no split, so its owner is found through the transaction it
/// was released from. A stranger must not trigger its delete; the owner still can.
#[tokio::test]
async fn test_retry_sync_of_a_released_record_only_serves_its_owner() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Released", "-211.50", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense = fx.linked_expense_id(transaction).expect("linked");
    put_splits(&fx, transaction, json!([])).await.unwrap();
    let released = released_records(&fx, transaction).remove(0);

    let server = create_test_server_with_split_sync(fx.service.clone()).await;
    let suffix = format!("r211_{}", Uuid::new_v4().simple());
    let stranger = register_unique_test_user(&server, &suffix).await.token;
    let path = format!("/api/v1/splits/{}/retry-sync", released.id);

    let refused = post_authenticated(&server, &path, &stranger, &json!({})).await;
    assert_status(&refused, 404);
    assert!(fx.stub.deleted_expense_ids().is_empty());
    assert_eq!(
        released_records(&fx, transaction)[0].sync_status,
        released.sync_status
    );

    let retried = post_authenticated(&server, &path, &fixture_token(&fx), &json!({})).await;
    assert_status(&retried, 200);
    assert_eq!(fx.stub.deleted_expense_ids(), vec![expense]);
}

// ============================================================================
// #231: bulk sync only serves the owner of the transaction or expense
// ============================================================================

fn bulk_push(transaction_id: Uuid) -> SyncItem {
    SyncItem {
        action: SyncAction::Push,
        transaction_id: Some(transaction_id),
        external_expense_id: None,
        provider_type: None,
    }
}

fn bulk_pull(expense_id: &str) -> SyncItem {
    SyncItem {
        action: SyncAction::Pull,
        transaction_id: None,
        external_expense_id: Some(expense_id.to_string()),
        provider_type: None,
    }
}

/// A 30.00 expense paid by the fixture's user, on which its first member owes 20.00.
/// The id is unique, as a real provider's is.
fn seed_shared_expense(fx: &GroupFixture) -> String {
    let expense_id = format!("shared231-{}", Uuid::new_v4().simple());
    fx.stub.seed_expense(external_expense(
        &expense_id,
        json!([
            {"external_user_id": fx.payer_external_id, "first_name": "Group",
             "last_name": "Payer", "paid_share": "30.00", "owed_share": "10.00"},
            {"external_user_id": fx.member_external_ids[0], "first_name": "Shared",
             "last_name": "Member", "paid_share": "0.00", "owed_share": "20.00"},
        ]),
    ));
    expense_id
}

/// A bulk push naming another user's transaction fails exactly like an unknown one,
/// whether it is linked with a mismatch (which would overwrite the expense) or not
/// synced yet (which would create one).
#[tokio::test]
async fn test_bulk_push_treats_another_users_transaction_as_unknown() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let stranger = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];
    let add = |title: &str, amount: &str| {
        fx.add_transaction_with_group(title, amount, "2026-12-01T12:00:00Z", None, &[arpit])
    };
    let mismatched = add("Mismatched", "-231.00");
    fx.service.send_split(mismatched).await.unwrap();
    {
        let mut conn = fx.pool.get().unwrap();
        diesel::update(transaction_splits::table.find(split_id_for(&fx, mismatched, arpit)))
            .set(transaction_splits::amount.eq(dec("12.34")))
            .execute(&mut conn)
            .unwrap();
    }
    let unsynced = add("Not synced", "-232.00");
    let record = record_for(&fx, mismatched, arpit, fx.provider_id).expect("record");
    let writes_before = provider_writes(&fx.stub);

    let items = [mismatched, unsynced, Uuid::new_v4()]
        .map(bulk_push)
        .to_vec();
    let report = execute_bulk_sync(&fx.service, &fx.pool, stranger.user_id, items).await;

    assert_eq!(report.summary.failed, 3, "{:?}", report.items);
    let unknown = report.items[2].error.clone().expect("an error");
    for item in &report.items {
        assert_eq!(item.status, "failed");
        assert_eq!(item.error.as_ref(), Some(&unknown));
        assert!(item.detail.is_none() && item.external_expense_id.is_none());
    }
    assert_eq!(provider_writes(&fx.stub), writes_before);
    let after = record_for(&fx, mismatched, arpit, fx.provider_id).expect("record");
    assert_eq!(after.updated_at, record.updated_at);
    assert!(record_for(&fx, unsynced, arpit, fx.provider_id).is_none());

    // The same pushes still work for the owner.
    fx.service.sync_transaction(unsynced).await.unwrap();
    choose_new_entry(unsynced);
    let items = [mismatched, unsynced].map(bulk_push).to_vec();
    let report = execute_bulk_sync(&fx.service, &fx.pool, fx.user_id, items).await;
    assert_eq!(report.summary.succeeded, 2, "{:?}", report.items);
    assert_eq!(
        fx.stub.updated_expense_ids(),
        vec![record.external_expense_id.expect("linked")]
    );
    assert_eq!(fx.stub.created_count(), 2);
}

/// Two users of one server on the same expense: each pull reads and writes only the
/// caller's own copy of it. It used to overwrite whichever user's record came first.
#[tokio::test]
async fn test_bulk_pull_of_a_shared_expense_only_touches_the_callers_records() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let other = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];
    let transaction =
        fx.add_transaction_with_group("Mine", "-50.00", "2026-12-01T12:00:00Z", None, &[arpit]);
    let expense_id = seed_shared_expense(&fx);
    fx.link_split_to_expense(arpit, transaction, &expense_id);
    let before = stored_splits(&fx.pool, transaction);
    let record = record_for(&fx, transaction, arpit, fx.provider_id).expect("record");
    let pull = |user_id: Uuid| {
        execute_bulk_sync(&fx.service, &fx.pool, user_id, vec![bulk_pull(&expense_id)])
    };

    // The other user has no record of it, so it is imported for them, once.
    let first = pull(other.user_id).await;
    assert_eq!(first.summary.succeeded, 1, "{:?}", first.items);
    let detail = first.items[0].detail.clone().expect("detail");
    assert_eq!(detail["sync_status"], "imported", "{}", detail);
    let theirs = first.items[0]
        .transaction_id
        .expect("their own transaction");
    assert_ne!(theirs, transaction);
    let again = pull(other.user_id).await;
    assert_eq!(again.items[0].transaction_id, Some(theirs), "{:?}", again);
    assert_eq!(imported_transactions(&other, &expense_id), 1);

    assert_eq!(stored_splits(&fx.pool, transaction), before);
    let after = record_for(&fx, transaction, arpit, fx.provider_id).expect("record");
    assert_eq!(after.updated_at, record.updated_at);

    // With two records on the expense, the owner's pull still finds their own.
    let mine = pull(fx.user_id).await;
    assert_eq!(mine.summary.succeeded, 1, "{:?}", mine.items);
    assert_eq!(mine.items[0].transaction_id, Some(transaction));
    assert_eq!(
        stored_splits(&fx.pool, transaction),
        vec![(arpit, dec("20.00"))]
    );
    assert_eq!(provider_writes(&fx.stub), [0; 4]);
}

/// An expense only another user can see is refused like an unknown one, also when that
/// user released it (#109), which has an answer of its own for its owner.
#[tokio::test]
async fn test_bulk_pull_treats_another_users_expense_as_unknown() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let stranger = setup_group_fixture(GroupFixtureOptions::default());
    let arpit = fx.person_ids[0];
    let link = |title: &str| {
        let transaction =
            fx.add_transaction_with_group(title, "-50.00", "2026-12-01T12:00:00Z", None, &[arpit]);
        let expense_id = seed_shared_expense(&fx);
        fx.link_split_to_expense(arpit, transaction, &expense_id);
        (transaction, expense_id)
    };
    let (transaction, linked) = link("Linked");
    let (released_from, released) = link("Released");
    put_splits(&fx, released_from, json!([])).await.unwrap();
    let before = stored_splits(&fx.pool, transaction);

    let unknown = format!("unknown-{}", Uuid::new_v4().simple());
    let ids = [&linked, &released, &unknown];
    let items = ids.map(|id| bulk_pull(id)).to_vec();
    let report =
        execute_bulk_sync(&stranger.service, &stranger.pool, stranger.user_id, items).await;

    assert_eq!(report.summary.failed, 3, "{:?}", report.items);
    for (item, id) in report.items.iter().zip(ids) {
        assert_eq!(
            item.error.clone().expect("an error").replace(id, "<id>"),
            "External expense <id> not found on provider"
        );
    }
    assert_eq!(stored_splits(&fx.pool, transaction), before);
    assert_eq!(provider_writes(&stranger.stub), [0; 4]);

    // The owner is still told what became of the released one.
    let items = vec![bulk_pull(&released)];
    let report = execute_bulk_sync(&fx.service, &fx.pool, fx.user_id, items).await;
    let error = report.items[0].error.clone().expect("an error");
    assert!(error.contains("waiting to be deleted"), "{}", error);
}

// ============================================================================
// #120: assigning a group checks the rows the transaction will end up with
// ============================================================================

/// Create a free-form split (no group) for `person_ids`, 10.00 each, synced off.
async fn create_free_form_split(ctx: &ApiGroupCtx, title: &str, person_ids: &[Uuid]) -> Uuid {
    let splits: Vec<serde_json::Value> = person_ids
        .iter()
        .map(|id| json!({"person_id": id, "amount": 10.00}))
        .collect();
    let created: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/transactions",
            &ctx.token,
            &json!({
                "account_id": ctx.account_id,
                "category_id": ctx.category_id,
                "title": title,
                "amount": -60.00,
                "date": "2026-12-01T12:00:00Z",
                "splits": splits,
                "skip_split_sync": true,
            }),
        )
        .await,
    );
    Uuid::parse_str(created["id"].as_str().unwrap()).unwrap()
}

/// The issue's reproduction: a free-form split for a non-member, then
/// `PUT {"split_group_id": A}` with no `splits`. That returned 200 and left the
/// transaction labelled A while holding a row for someone outside A.
#[tokio::test]
async fn test_assigning_a_group_refuses_stored_rows_for_non_members() {
    let ctx = setup_api_group_ctx("assign_stored").await;
    // person_ids[3] is in group B only.
    let transaction_id = create_free_form_split(&ctx, "Free-form", &[ctx.person_ids[3]]).await;
    let rows_before = stored_splits(&ctx.pool, transaction_id);

    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"split_group_id": ctx.group_a}),
    )
    .await;

    assert_eq!(
        response.status_code().as_u16(),
        422,
        "Labelling a split with a group that does not cover its rows must be refused, body: {:?}",
        response.text()
    );
    assert!(response.text().contains("Member 4"), "{}", response.text());
    assert_eq!(stored_split_group_id(&ctx.pool, transaction_id), None);
    assert_eq!(stored_splits(&ctx.pool, transaction_id), rows_before);
}

/// Same, but the PUT re-sends the existing rows alongside the new group, the way the UI
/// would. The stored rows must not grandfather themselves into a group they never had.
#[tokio::test]
async fn test_assigning_a_group_refuses_resent_rows_for_non_members() {
    let ctx = setup_api_group_ctx("assign_resent").await;
    let transaction_id =
        create_free_form_split(&ctx, "Free-form", &[ctx.person_ids[0], ctx.person_ids[3]]).await;

    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({
            "split_group_id": ctx.group_a,
            "splits": [
                {"person_id": ctx.person_ids[0], "amount": 10.00},
                {"person_id": ctx.person_ids[3], "amount": 10.00},
            ],
        }),
    )
    .await;

    assert_eq!(response.status_code().as_u16(), 422, "{}", response.text());
    let body = response.text();
    assert!(body.contains("Member 4"), "{}", body);
    assert!(
        !body.contains("Member 1"),
        "Only the non-member is named: {}",
        body
    );
    assert_eq!(stored_split_group_id(&ctx.pool, transaction_id), None);
}

/// Switching from one group to another re-checks the stored rows too: A -> B with no
/// `splits` while the rows belong to A's members only.
#[tokio::test]
async fn test_switching_groups_without_splits_refuses_rows_outside_the_new_group() {
    let ctx = setup_api_group_ctx("switch_stored").await;
    let transaction_id = create_free_form_split(&ctx, "In A", &[ctx.person_ids[0]]).await;
    let set_a = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"split_group_id": ctx.group_a}),
    )
    .await;
    assert_eq!(set_a.status_code().as_u16(), 200, "{}", set_a.text());

    let to_b = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"split_group_id": ctx.group_b}),
    )
    .await;

    assert_eq!(to_b.status_code().as_u16(), 422, "{}", to_b.text());
    assert!(to_b.text().contains("Member 1"), "{}", to_b.text());
    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        Some(ctx.group_a)
    );
}

/// A group whose members cover every row is assigned as before.
#[tokio::test]
async fn test_assigning_a_group_that_covers_the_rows_is_accepted() {
    let ctx = setup_api_group_ctx("assign_ok").await;
    let transaction_id =
        create_free_form_split(&ctx, "Covered", &[ctx.person_ids[0], ctx.person_ids[2]]).await;

    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"split_group_id": ctx.group_a}),
    )
    .await;

    assert_eq!(response.status_code().as_u16(), 200, "{}", response.text());
    assert_eq!(
        stored_split_group_id(&ctx.pool, transaction_id),
        Some(ctx.group_a)
    );
}

/// The hazard #120 had to avoid: after a member leaves the group, the UI's title-only
/// edit re-sends the SAME group and the preserved rows. That is not a group change, so
/// the departed member's row stays grandfathered and the edit saves.
#[tokio::test]
async fn test_resending_the_same_group_keeps_departed_members_grandfathered() {
    let ctx = setup_api_group_ctx("same_group").await;
    let transaction_id = create_free_form_split(
        &ctx,
        "Before the change",
        &[ctx.person_ids[0], ctx.person_ids[1]],
    )
    .await;
    let set_a = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({"split_group_id": ctx.group_a}),
    )
    .await;
    assert_eq!(set_a.status_code().as_u16(), 200, "{}", set_a.text());

    // Member 2 leaves group A.
    let membership = put_authenticated(
        &ctx.server,
        &format!("/api/v1/split-groups/{}/members", ctx.group_a),
        &ctx.token,
        &json!({"person_ids": [ctx.person_ids[0], ctx.person_ids[2]]}),
    )
    .await;
    assert!(
        membership.status_code().is_success(),
        "{}",
        membership.text()
    );

    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/transactions/{}", transaction_id),
        &ctx.token,
        &json!({
            "title": "Renamed",
            "split_group_id": ctx.group_a,
            "splits": [
                {"person_id": ctx.person_ids[0], "amount": 10.00},
                {"person_id": ctx.person_ids[1], "amount": 10.00},
            ],
        }),
    )
    .await;

    assert_eq!(
        response.status_code().as_u16(),
        200,
        "A title-only edit after a membership change must still save, body: {:?}",
        response.text()
    );
    assert_eq!(stored_splits(&ctx.pool, transaction_id).len(), 2);
}

// ============================================================================
// #110: GET /split-groups issues a constant number of queries
// ============================================================================

/// Counts every SQL statement started on any connection of one pool.
#[derive(Debug, Clone)]
struct QueryCounter(Arc<std::sync::atomic::AtomicUsize>);

impl diesel::r2d2::CustomizeConnection<diesel::PgConnection, diesel::r2d2::Error> for QueryCounter {
    fn on_acquire(&self, conn: &mut diesel::PgConnection) -> Result<(), diesel::r2d2::Error> {
        let counter = self.0.clone();
        conn.set_instrumentation(move |event: diesel::connection::InstrumentationEvent<'_>| {
            if matches!(
                event,
                diesel::connection::InstrumentationEvent::StartQuery { .. }
            ) {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        });
        Ok(())
    }
}

/// One split group for the query-count test, named `Count <index>`.
///
/// Member 0 is mapped to SplitPro (the WRONG provider for a Splitwise group), member 1
/// to Splitwise, member 2 to nothing. Odd-indexed groups have no provider mapping.
/// The group carries `index + 1` live transactions plus one deleted one.
struct CountedGroupSeed {
    user_id: Uuid,
    account_id: Uuid,
    splitwise_id: Uuid,
    splitpro_id: Uuid,
}

impl CountedGroupSeed {
    fn add(&self, conn: &mut diesel::PgConnection, index: usize, member_count: usize) -> Uuid {
        let group = diesel::insert_into(split_groups::table)
            .values(&NewSplitGroup {
                user_id: self.user_id,
                name: format!("Count {}", index),
            })
            .get_result::<master_of_coin_backend::models::SplitGroup>(conn)
            .expect("Failed to create split group");

        for member in 0..member_count {
            let person = PersonFactory::new(self.user_id)
                .name(&format!("Count {} member {}", index, member))
                .build(conn);
            diesel::insert_into(split_group_members::table)
                .values(&NewSplitGroupMember {
                    split_group_id: group.id,
                    person_id: person.id,
                })
                .execute(conn)
                .expect("Failed to add group member");
            let provider = match member {
                0 => Some(self.splitpro_id),
                1 => Some(self.splitwise_id),
                _ => None,
            };
            if let Some(split_provider_id) = provider {
                diesel::insert_into(person_split_configs::table)
                    .values(&NewPersonSplitConfig {
                        person_id: person.id,
                        split_provider_id,
                        external_user_id: format!("count-{}-{}", index, member),
                    })
                    .execute(conn)
                    .expect("Failed to map member");
            }
        }

        if index.is_multiple_of(2) {
            diesel::insert_into(split_group_configs::table)
                .values(&NewSplitGroupConfig {
                    split_group_id: group.id,
                    split_provider_id: self.splitwise_id,
                    external_group_id: format!("77{}", index),
                })
                .execute(conn)
                .expect("Failed to map group");
        }

        for transaction in 0..=index + 1 {
            let created = TransactionFactory::new(self.user_id, self.account_id)
                .title(&format!("Count {} txn {}", index, transaction))
                .build(conn);
            // The last one is deleted: it must not be counted.
            let deleted = transaction == index + 1;
            diesel::update(transactions::table.find(created.id))
                .set((
                    transactions::split_group_id.eq(Some(group.id)),
                    transactions::is_deleted.eq(deleted),
                ))
                .execute(conn)
                .expect("Failed to label transaction");
        }

        group.id
    }
}

/// `GET /split-groups` on the counting server: the body and how many queries it took.
async fn counted_list(
    server: &axum_test::TestServer,
    token: &str,
    queries: &std::sync::atomic::AtomicUsize,
) -> (Vec<serde_json::Value>, usize) {
    queries.store(0, std::sync::atomic::Ordering::SeqCst);
    let body: serde_json::Value =
        extract_json(get_authenticated(server, "/api/v1/split-groups", token).await);
    let count = queries.load(std::sync::atomic::Ordering::SeqCst);
    (body.as_array().expect("list is an array").clone(), count)
}

/// Assert one listed group against what `CountedGroupSeed::add` stored.
fn assert_counted_group(group: &serde_json::Value, splitwise_id: Uuid) {
    let name = group["name"].as_str().unwrap();
    let index: usize = name.trim_start_matches("Count ").parse().unwrap();
    assert_eq!(
        group["transaction_count"],
        (index + 1) as i64,
        "{}: live transactions only, the deleted one is not counted",
        name
    );

    let members = group["members"].as_array().unwrap();
    assert_eq!(group["split_ways"], members.len() as i64 + 1, "{}", name);
    let flags: Vec<bool> = members
        .iter()
        .map(|member| member["has_provider_mapping"].as_bool().unwrap())
        .collect();

    if index.is_multiple_of(2) {
        assert_eq!(
            group["config"]["split_provider_id"],
            splitwise_id.to_string()
        );
        assert_eq!(group["config"]["provider_type"], "splitwise");
        assert_eq!(group["config"]["external_group_id"], format!("77{}", index));
        // Member 0 is on SplitPro (wrong provider), 1 on Splitwise, 2 on nothing.
        let expected: Vec<bool> = (0..members.len()).map(|member| member == 1).collect();
        assert_eq!(flags, expected, "{}: per-member provider mapping", name);
    } else {
        assert!(group["config"].is_null(), "{}: unmapped group", name);
        // Any mapping counts here: only member 2 is on nothing, and only that member's
        // split row is refused when the group has no config (#106, #147).
        let expected: Vec<bool> = (0..members.len()).map(|member| member < 2).collect();
        assert_eq!(flags, expected, "{}: mapped to any provider", name);
    }
}

/// `GET /split-groups` runs the same number of queries for one group of one member as
/// for eight groups of three, and its body is unchanged by the batching.
///
/// #110: the handler used to issue a config, provider and count query per group plus a
/// `person_split_configs` lookup per member. The request runs on its own pool whose
/// connections count every statement, so other tests running in parallel on the shared
/// pool cannot move the number.
#[tokio::test]
async fn test_list_split_groups_query_count_is_constant() {
    let shared = create_test_server().await;
    let pool = get_test_db_pool();
    let timestamp = Utc::now().timestamp_nanos_opt().unwrap();
    let auth = register_test_user(
        &shared,
        &format!("sg_count_{}", timestamp),
        &format!("sg_count_{}@example.com", timestamp),
        "SecurePass123!",
        "Split Group Counter",
    )
    .await;
    let user_id = auth.user.id;
    let _cleanup = UserCleanup {
        pool: pool.clone(),
        user_id,
    };

    let queries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted_pool = diesel::r2d2::Pool::builder()
        .max_size(2)
        .min_idle(Some(1))
        // r2d2's checkout ping is a query too; leave it out so the count is the handler's.
        .test_on_check_out(false)
        .connection_customizer(Box::new(QueryCounter(queries.clone())))
        .build(
            diesel::r2d2::ConnectionManager::<diesel::PgConnection>::new(get_test_database_url()),
        )
        .expect("Failed to build the counting pool");
    let counted = create_test_server_with_pool(counted_pool).await;

    let mut conn = pool.get().expect("Failed to get DB connection");
    let account = AccountFactory::new(user_id)
        .name("Count Account")
        .build(&mut conn);
    let mut provider_of = |provider_type| {
        diesel::insert_into(split_providers::table)
            .values(&NewSplitProvider {
                user_id,
                provider_type,
                credentials: json!({"encrypted": "unused by the list endpoint"}),
                is_active: true,
            })
            .get_result::<SplitProvider>(&mut conn)
            .expect("Failed to create split provider")
            .id
    };
    let splitwise_id = provider_of(SplitProviderType::Splitwise);
    let splitpro_id = provider_of(SplitProviderType::SplitPro);
    let seed = CountedGroupSeed {
        user_id,
        account_id: account.id,
        splitwise_id,
        splitpro_id,
    };

    // One mapped group, one member.
    seed.add(&mut conn, 0, 1);
    let (small, small_queries) = counted_list(&counted, &auth.token, &queries).await;
    assert_eq!(small.len(), 1);
    small
        .iter()
        .for_each(|group| assert_counted_group(group, splitwise_id));

    // Eight groups, three members each on the new ones, half mapped.
    for index in 1..8 {
        seed.add(&mut conn, index, 3);
    }
    let (large, large_queries) = counted_list(&counted, &auth.token, &queries).await;
    assert_eq!(large.len(), 8);
    large
        .iter()
        .for_each(|group| assert_counted_group(group, splitwise_id));

    // The single-group endpoint has its own code path: it must say the same thing.
    for listed in &large {
        let path = format!("/api/v1/split-groups/{}", listed["id"].as_str().unwrap());
        let one: serde_json::Value =
            extract_json(get_authenticated(&shared, &path, &auth.token).await);
        assert_eq!(one["members"], listed["members"], "{}", listed["name"]);
    }

    assert_eq!(
        large_queries, small_queries,
        "GET /split-groups must not fan out per group or per member: {} queries for 1 group \
         of 1 member, {} for 8 groups of 22 members",
        small_queries, large_queries
    );
    assert!(
        small_queries <= 10,
        "expected a handful of batched queries, got {}",
        small_queries
    );
}

// ============================================================================
// Importing a provider expense is all-or-nothing (#116)
// ============================================================================

fn external_expense(id: &str, users: serde_json::Value) -> ExternalExpenseDetail {
    serde_json::from_value(json!({
        "external_expense_id": id,
        "description": "Imported dinner",
        "cost": "30.00",
        "currency_code": "EUR",
        "date": "2026-12-01T12:00:00Z",
        "users": users,
    }))
    .unwrap()
}

/// Transactions an import of `expense_id` created (their notes name the expense).
fn imported_transactions(fx: &GroupFixture, expense_id: &str) -> i64 {
    let mut conn = fx.pool.get().unwrap();
    transactions::table
        .filter(transactions::user_id.eq(fx.user_id))
        .filter(transactions::notes.like(format!("%{}%", expense_id)))
        .count()
        .get_result(&mut conn)
        .unwrap()
}

fn people_named(fx: &GroupFixture, name: &str) -> i64 {
    let mut conn = fx.pool.get().unwrap();
    master_of_coin_backend::schema::people::table
        .filter(master_of_coin_backend::schema::people::user_id.eq(fx.user_id))
        .filter(master_of_coin_backend::schema::people::name.eq(name))
        .count()
        .get_result(&mut conn)
        .unwrap()
}

/// Make the sync-record write for `expense_id` fail, the last write of an import.
fn fail_link_of(fx: &GroupFixture, expense_id: &str) -> InjectedWriteFailure {
    InjectedWriteFailure::new(
        &fx.pool,
        "INSERT",
        "split_sync_records",
        &format!("NEW.external_expense_id = '{}'", expense_id),
    )
}

async fn assert_import_is_all_or_nothing(
    fx: &GroupFixture,
    expense: &ExternalExpenseDetail,
    new_person: &str,
) {
    let expense_id = expense.external_expense_id.clone();
    let result = {
        let _fail = fail_link_of(fx, &expense_id);
        fx.service
            .sync_external_expense(fx.user_id, expense, fx.provider_id)
            .await
    };
    assert!(
        result.is_err(),
        "a failed link must fail the import, not be logged and dropped: {:?}",
        result
    );
    assert_eq!(
        imported_transactions(fx, &expense_id),
        0,
        "no unlinked transaction may be left behind (the next import would duplicate it)"
    );
    assert_eq!(
        people_named(fx, new_person),
        0,
        "the auto-created person rolls back with the import"
    );

    // Nothing half-done blocks the retry, and the retry links, so a third import
    // is recognised as already linked instead of creating a duplicate.
    let first = fx
        .service
        .sync_external_expense(fx.user_id, expense, fx.provider_id)
        .await
        .expect("the retried import succeeds");
    assert_eq!(first["status"], "imported", "{}", first);
    let again = fx
        .service
        .sync_external_expense(fx.user_id, expense, fx.provider_id)
        .await
        .unwrap();
    assert_eq!(again["status"], "already_linked", "{}", again);
    assert_eq!(imported_transactions(fx, &expense_id), 1);
    assert_eq!(people_named(fx, new_person), 1);
}

#[tokio::test]
async fn test_import_paid_by_someone_else_is_all_or_nothing() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let expense_id = format!("imp116d{}", &Uuid::new_v4().simple().to_string()[..10]);
    let expense = external_expense(
        &expense_id,
        json!([
            {"external_user_id": "900001", "first_name": "Group", "last_name": "Payer",
             "paid_share": "0.00", "owed_share": "15.00"},
            {"external_user_id": "990116", "first_name": "Newly", "last_name": "Paying",
             "paid_share": "30.00", "owed_share": "15.00"},
        ]),
    );
    assert_import_is_all_or_nothing(&fx, &expense, "Newly Paying").await;
}

#[tokio::test]
async fn test_import_paid_by_me_is_all_or_nothing() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let expense_id = format!("imp116m{}", &Uuid::new_v4().simple().to_string()[..10]);
    let expense = external_expense(
        &expense_id,
        json!([
            {"external_user_id": "900001", "first_name": "Group", "last_name": "Payer",
             "paid_share": "30.00", "owed_share": "10.00"},
            {"external_user_id": "990117", "first_name": "Newly", "last_name": "Owing",
             "paid_share": "0.00", "owed_share": "20.00"},
        ]),
    );
    assert_import_is_all_or_nothing(&fx, &expense, "Newly Owing").await;
}

// ============================================================================
// #113: deferred review items
// ============================================================================

/// A bulk sync of N grouped transactions reads the provider's groups ONCE.
///
/// Every grouped push validates membership against `get_groups`, which on Splitwise
/// returns every group with every member. Before the run cache, a three-item bulk sync
/// made three of those calls, and a 429 on any of them failed that push.
#[tokio::test]
async fn test_bulk_sync_reads_provider_groups_once_per_run() {
    use master_of_coin_backend::models::bulk_sync::{SyncAction, SyncItem};
    use master_of_coin_backend::services::bulk_sync_service::execute_bulk_sync;

    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let items: Vec<SyncItem> = ["-101.00", "-102.00", "-103.00"]
        .iter()
        .map(|amount| SyncItem {
            action: SyncAction::Push,
            transaction_id: Some(fx.add_group_transaction(
                "Grouped bulk push",
                amount,
                "2026-12-01T12:00:00Z",
            )),
            external_expense_id: None,
            provider_type: None,
        })
        .collect();
    for item in &items {
        let id = item.transaction_id.unwrap();
        fx.service.sync_transaction(id).await.unwrap();
        choose_new_entry(id);
    }

    let report = execute_bulk_sync(&fx.service, &fx.pool, fx.user_id, items).await;

    assert_eq!(report.summary.succeeded, 3, "report: {:?}", report.items);
    assert_eq!(fx.stub.created_count(), 3);
    assert_eq!(
        fx.stub.created_group_ids(),
        vec![Some(103_140_176_i64); 3],
        "Every pushed expense must still land in the mapped group"
    );
    assert_eq!(
        fx.stub.get_groups_calls(),
        1,
        "One bulk run must read the provider's groups once, not once per item"
    );
}

/// Outside a run nothing is cached: two separate pushes read the groups twice, so a
/// provider-side membership change is seen by the next single push.
#[tokio::test]
async fn test_single_pushes_read_provider_groups_fresh() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());

    for amount in ["-111.00", "-112.00"] {
        let transaction =
            fx.add_group_transaction("Grouped single push", amount, "2026-12-02T12:00:00Z");
        fx.service
            .send_split(transaction)
            .await
            .expect("Sync should succeed");
    }

    assert_eq!(fx.stub.created_count(), 2);
    assert_eq!(
        fx.stub.get_groups_calls(),
        2,
        "A push outside a sync run must not reuse an earlier listing"
    );
}

/// A failed listing is not cached: the next push in the same run asks again.
#[tokio::test]
async fn test_a_failed_group_listing_is_not_cached_for_the_run() {
    let fx = setup_group_fixture(GroupFixtureOptions {
        shape: ProviderGroupShape::NotSupported,
        ..GroupFixtureOptions::default()
    });
    let run = fx.service.for_sync_run();

    for amount in ["-121.00", "-122.00"] {
        let transaction =
            fx.add_group_transaction("Unlistable group", amount, "2026-12-03T12:00:00Z");
        assert!(run.send_split(transaction).await.is_err());
    }

    assert_eq!(fx.stub.created_count(), 0);
    assert_eq!(fx.stub.get_groups_calls(), 2);
}

/// Give the API context's user a second provider and map `group_a` on both, the state
/// the day SplitPro can list its groups. Returns (splitwise_id, splitpro_id).
fn map_group_on_two_providers(ctx: &ApiGroupCtx) -> (Uuid, Uuid) {
    let mut conn = ctx.pool.get().expect("Failed to get DB connection");
    let mut ids = Vec::new();
    for (provider_type, external_group_id) in [
        (SplitProviderType::Splitwise, "7771"),
        (SplitProviderType::SplitPro, "8881"),
    ] {
        let provider = diesel::insert_into(split_providers::table)
            .values(&NewSplitProvider {
                user_id: ctx._cleanup.user_id,
                provider_type,
                credentials: json!({"encrypted": "unused-by-config-endpoints"}),
                is_active: true,
            })
            .get_result::<SplitProvider>(&mut conn)
            .expect("Failed to create split provider");
        diesel::insert_into(split_group_configs::table)
            .values(&NewSplitGroupConfig {
                split_group_id: ctx.group_a,
                split_provider_id: provider.id,
                external_group_id: external_group_id.to_string(),
            })
            .execute(&mut conn)
            .expect("Failed to map group");
        ids.push(provider.id);
    }
    (ids[0], ids[1])
}

fn stored_config_providers(pool: &DbPool, group_id: Uuid) -> Vec<Uuid> {
    let mut conn = pool.get().expect("Failed to get DB connection");
    let mut ids = split_group_configs::table
        .filter(split_group_configs::split_group_id.eq(group_id))
        .select(split_group_configs::split_provider_id)
        .load::<Uuid>(&mut conn)
        .expect("Failed to load configs");
    ids.sort();
    ids
}

/// With two mappings, `DELETE /config` used to unlink whichever sorted first. It now
/// refuses until the caller names one, and then removes exactly that one.
#[tokio::test]
async fn test_config_endpoints_name_the_mapping_when_a_group_has_two() {
    let ctx = setup_api_group_ctx("twomaps").await;
    let (splitwise_id, splitpro_id) = map_group_on_two_providers(&ctx);
    let base = format!("/api/v1/split-groups/{}/config", ctx.group_a);

    let response = delete_authenticated(&ctx.server, &base, &ctx.token).await;
    assert_status(&response, 422);
    assert!(response.text().contains("split_provider_id"));
    let mut both = vec![splitwise_id, splitpro_id];
    both.sort();
    assert_eq!(
        stored_config_providers(&ctx.pool, ctx.group_a),
        both,
        "An unnamed delete must remove nothing"
    );

    let response = get_authenticated(&ctx.server, &base, &ctx.token).await;
    assert_status(&response, 422);

    let named = format!("{}?split_provider_id={}", base, splitpro_id);
    let config: serde_json::Value =
        extract_json(get_authenticated(&ctx.server, &named, &ctx.token).await);
    assert_eq!(config["split_provider_id"], splitpro_id.to_string());
    assert_eq!(config["external_group_id"], "8881");

    let response = delete_authenticated(&ctx.server, &named, &ctx.token).await;
    assert_status(&response, 204);
    assert_eq!(
        stored_config_providers(&ctx.pool, ctx.group_a),
        vec![splitwise_id],
        "A named delete must remove that provider's mapping and only that one"
    );

    // Back to one mapping: the unnamed form works as it always did.
    let config: serde_json::Value =
        extract_json(get_authenticated(&ctx.server, &base, &ctx.token).await);
    assert_eq!(config["split_provider_id"], splitwise_id.to_string());

    // Naming a provider the group is not mapped on is a 404, not a fallback.
    let response = delete_authenticated(&ctx.server, &named, &ctx.token).await;
    assert_status(&response, 404);
    assert_eq!(
        stored_config_providers(&ctx.pool, ctx.group_a),
        vec![splitwise_id]
    );
}

/// `person_ids` is capped before validation issues one query per id.
#[tokio::test]
async fn test_group_member_list_is_capped() {
    use master_of_coin_backend::handlers::split_groups::MAX_SPLIT_GROUP_MEMBERS;

    let ctx = setup_api_group_ctx("membercap").await;
    let too_many: Vec<Uuid> = (0..=MAX_SPLIT_GROUP_MEMBERS)
        .map(|_| Uuid::new_v4())
        .collect();

    let response = post_authenticated(
        &ctx.server,
        "/api/v1/split-groups",
        &ctx.token,
        &json!({"name": "Too big", "person_ids": too_many}),
    )
    .await;
    assert_status(&response, 422);
    assert!(response.text().contains("at most"));

    let response = put_authenticated(
        &ctx.server,
        &format!("/api/v1/split-groups/{}/members", ctx.group_a),
        &ctx.token,
        &json!({"person_ids": too_many}),
    )
    .await;
    assert_status(&response, 422);
    assert!(response.text().contains("at most"));
}

// ============================================================================
// #252: the paid shares pushed for a "paid by others" expense
// ============================================================================

/// The owner first, then the fixture's members, one per `(paid, owed)` pair.
fn expense_participants(
    fx: &GroupFixture,
    shares: &[(&str, &str)],
) -> Vec<ExpenseParticipantInput> {
    std::iter::once(&fx.payer_external_id)
        .chain(&fx.member_external_ids)
        .zip(shares)
        .map(|(external_user_id, (paid, owed))| ExpenseParticipantInput {
            name: external_user_id.clone(),
            external_user_id: Some(external_user_id.clone()),
            paid_share: paid.to_string(),
            owed_share: owed.to_string(),
        })
        .collect()
}

/// Saves a 90.00 expense paid by others and pushes it. Returns the transaction id.
async fn push_paid_by_others(fx: &GroupFixture, shares: &[(&str, &str)]) -> Uuid {
    let created = debt_transaction_service::create_debt_transaction(
        &fx.pool,
        fx.user_id,
        CreateDebtTransactionRequest {
            payer_person_id: fx.person_ids[0],
            currency: Some(CurrencyCode::Eur),
            category_id: None,
            title: "Dinner paid by others".to_string(),
            amount: -30.0,
            date: Utc::now(),
            notes: None,
            total_cost: Some(90.0),
            expense_participants: Some(expense_participants(fx, shares)),
            parts: None,
            split_links: Vec::new(),
        },
    )
    .await
    .expect("the expense must save");
    fx.service.send_split(created.id).await.unwrap();
    created.id
}

/// Saves new expense details and pushes them, the way an edit does.
async fn edit_paid_by_others(
    fx: &GroupFixture,
    transaction_id: Uuid,
    total_cost: f64,
    shares: &[(&str, &str)],
) {
    debt_transaction_service::update_expense_details(
        &fx.pool,
        fx.user_id,
        transaction_id,
        UpdateExpenseDetailsRequest {
            total_cost,
            expense_participants: expense_participants(fx, shares),
            parts: None,
        },
    )
    .await
    .expect("the edit must save");
    fx.service.sync_on_update(transaction_id).await.unwrap();
}

/// The cost and `(paid, owed)` pairs of the only expense on the stub.
fn pushed_expense(fx: &GroupFixture) -> (String, Vec<(String, String)>) {
    let mut expenses = fx.stub.expenses();
    assert_eq!(expenses.len(), 1, "exactly one expense must exist");
    let expense = expenses.remove(0);
    let shares = expense
        .users
        .into_iter()
        .map(|user| (user.paid_share, user.owed_share))
        .collect();
    (expense.cost, shares)
}

fn pairs(shares: &[(&str, &str)]) -> Vec<(String, String)> {
    shares
        .iter()
        .map(|(paid, owed)| (paid.to_string(), owed.to_string()))
        .collect()
}

#[tokio::test]
async fn test_create_push_with_two_payers_sends_both_stored_shares() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let shares = [("0.00", "30.00"), ("10.00", "25.00"), ("80.00", "35.00")];

    push_paid_by_others(&fx, &shares).await;

    assert_eq!(pushed_expense(&fx), ("90.00".to_string(), pairs(&shares)));
    assert!(fx.stub.updated_expense_ids().is_empty());
}

#[tokio::test]
async fn test_update_push_with_two_payers_sends_both_stored_shares() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let id = push_paid_by_others(
        &fx,
        &[("0.00", "30.00"), ("90.00", "25.00"), ("0.00", "35.00")],
    )
    .await;

    let shares = [("0.00", "40.50"), ("20.50", "25.00"), ("80.00", "35.00")];
    edit_paid_by_others(&fx, id, 100.5, &shares).await;

    assert_eq!(fx.stub.updated_expense_ids().len(), 1);
    assert_eq!(pushed_expense(&fx), ("100.50".to_string(), pairs(&shares)));
}

/// The stored share is stale on purpose: one payer paid the whole bill, whatever it says.
#[tokio::test]
async fn test_create_and_update_push_with_one_payer_send_the_full_cost() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let id = push_paid_by_others(&fx, &[("0.00", "30.00"), ("70.00", "60.00")]).await;
    assert_eq!(
        pushed_expense(&fx),
        (
            "90.00".to_string(),
            pairs(&[("0.00", "30.00"), ("90.00", "60.00")])
        )
    );

    edit_paid_by_others(&fx, id, 100.5, &[("0.00", "40.50"), ("90.00", "60.00")]).await;
    assert_eq!(fx.stub.updated_expense_ids().len(), 1);
    assert_eq!(
        pushed_expense(&fx),
        (
            "100.50".to_string(),
            pairs(&[("0.00", "40.50"), ("100.50", "60.00")])
        )
    );
}

/// SplitPro stores one payer per expense, so a bill two people paid is refused before anything
/// is sent.
/// Port 9 has no listener: a push that gets past the check fails with a network error.
#[tokio::test]
async fn test_splitpro_refuses_an_expense_with_two_payers() {
    use master_of_coin_backend::services::split_provider::{
        CreateExternalExpense, ExpenseUser, SplitProProvider, UpdateExternalExpense,
    };

    let provider = SplitProProvider::new(reqwest::Client::new());
    let credentials = json!({
        "base_url": "http://127.0.0.1:9",
        "session_token": "stub-token",
        "splitpro_user_id": 1,
    });
    let users = |shares: &[(&str, &str)]| -> Vec<ExpenseUser> {
        shares
            .iter()
            .enumerate()
            .map(|(i, (paid, owed))| ExpenseUser {
                external_user_id: (i + 1).to_string(),
                paid_share: paid.to_string(),
                owed_share: owed.to_string(),
            })
            .collect()
    };
    let create = |users: Vec<ExpenseUser>| CreateExternalExpense {
        description: "Dinner".to_string(),
        cost: "90.00".to_string(),
        currency_code: "EUR".to_string(),
        date: Utc::now(),
        group_id: None,
        users,
        notes: None,
    };
    let two = users(&[("0.00", "30.00"), ("10.00", "25.00"), ("80.00", "35.00")]);
    let refusal = "Not supported by this provider: SplitPro allows one payer per expense, \
                   but 2 people paid for this one";

    let error = provider
        .create_expense(&credentials, create(two.clone()))
        .await
        .expect_err("two payers must be refused on create");
    assert_eq!(error.to_string(), refusal);

    let update = UpdateExternalExpense {
        description: None,
        cost: Some("90.00".to_string()),
        currency_code: None,
        date: None,
        group_id: None,
        remove_from_group: false,
        users: Some(two),
        notes: None,
    };
    let error = provider
        .update_expense(&credentials, "expense-1", update)
        .await
        .expect_err("two payers must be refused on update");
    assert_eq!(error.to_string(), refusal);

    let one = users(&[("0.00", "30.00"), ("90.00", "60.00")]);
    let error = provider
        .create_expense(&credentials, create(one))
        .await
        .expect_err("nothing listens on port 9");
    assert!(
        error.to_string().starts_with("Network error"),
        "one payer must get past the check: {}",
        error
    );
}

// ============================================================================
// #262: the trash names the expenses a provider still has
// ============================================================================

/// `remaining_expenses` of one transaction, as GET /transactions?is_deleted=true lists it.
async fn remaining_expenses(fx: &GroupFixture, transaction_id: Uuid) -> Vec<serde_json::Value> {
    let server = create_test_server_with_split_sync(fx.service.clone()).await;
    let path = "/api/v1/transactions?is_deleted=true";
    let response = get_authenticated(&server, path, &fixture_token(fx)).await;
    assert_status(&response, 200);
    let listed: Vec<serde_json::Value> = extract_json(response);
    let row = listed
        .iter()
        .find(|t| t["id"] == json!(transaction_id))
        .expect("the transaction is in the trash");
    // Left out when empty, so a clean row looks as it always did.
    row.get("remaining_expenses")
        .map(|expenses| expenses.as_array().expect("a list").clone())
        .unwrap_or_default()
}

/// The delete answered 200 while the expense stayed on the provider, and nothing in the
/// trash said so. One entry per expense, however many people share it, and its retry is
/// never used up: a delete that is still owed has to stay possible.
#[tokio::test]
async fn test_trash_names_an_expense_whose_delete_failed_until_it_is_gone() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Boat", "-262.10", "2026-12-01T12:00:00Z");
    let clean = fx.add_group_transaction("Train", "-262.20", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    fx.service.send_split(clean).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).expect("linked");
    assert!(sync_records(&fx, transaction).len() > 1, "several people");

    soft_delete(&fx, clean).await.expect("deleted everywhere");
    fx.stub.fail_deletes(Some("provider is down"));
    soft_delete(&fx, transaction)
        .await
        .expect_err("the remote delete fails");

    assert!(remaining_expenses(&fx, clean).await.is_empty());
    let remaining = remaining_expenses(&fx, transaction).await;
    assert_eq!(remaining.len(), 1, "{:?}", remaining);
    assert_eq!(remaining[0]["external_expense_id"], json!(expense_id));
    assert_eq!(remaining[0]["sync_status"], "failed");
    assert_eq!(remaining[0]["provider_type"], "splitwise");
    assert_eq!(
        remaining[0]["external_url"],
        format!("https://www.splitwise.com/expenses/{}", expense_id)
    );
    let reason = remaining[0]["last_error"].as_str().unwrap_or_default();
    assert!(reason.contains("provider is down"), "{}", reason);

    let server = create_test_server_with_split_sync(fx.service.clone()).await;
    let token = fixture_token(&fx);
    let retry = format!(
        "/api/v1/splits/{}/retry-sync",
        remaining[0]["id"].as_str().expect("a record id")
    );
    for attempt in 1..=6 {
        let refused = post_authenticated(&server, &retry, &token, &json!({})).await;
        assert_eq!(refused.status_code().as_u16(), 502, "attempt {}", attempt);
        assert!(refused.text().contains("provider is down"));
    }
    assert_eq!(remaining_expenses(&fx, transaction).await.len(), 1);

    fx.stub.fail_deletes(None);
    let retried = post_authenticated(&server, &retry, &token, &json!({})).await;
    assert_status(&retried, 200);
    assert!(!fx.stub.expense_ids().contains(&expense_id));
    assert!(remaining_expenses(&fx, transaction).await.is_empty());
}

/// An expense the transaction stopped sharing before it was deleted (#109) hangs on no
/// split, so the splits can't show it.
#[tokio::test]
async fn test_trash_names_an_expense_released_before_the_delete() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Unsplit", "-262.30", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();
    let expense_id = fx.linked_expense_id(transaction).expect("linked");
    fx.stub.fail_deletes(Some("provider is down"));
    put_splits(&fx, transaction, json!([])).await.unwrap();
    fx.service
        .sync_on_update(transaction)
        .await
        .expect_err("the release fails");
    soft_delete(&fx, transaction).await.expect("no splits left");

    let remaining = remaining_expenses(&fx, transaction).await;
    assert_eq!(remaining.len(), 1, "{:?}", remaining);
    assert_eq!(remaining[0]["external_expense_id"], json!(expense_id));
    assert!(remaining[0]["transaction_split_id"].is_null());

    fx.stub.fail_deletes(None);
    let released = released_records(&fx, transaction).remove(0);
    fx.service.retry_failed_sync(released.id).await.unwrap();
    assert!(remaining_expenses(&fx, transaction).await.is_empty());
}

/// Only the trash carries the list: a live transaction's expense belongs on the provider.
#[tokio::test]
async fn test_live_transactions_list_no_remaining_expenses() {
    let fx = setup_group_fixture(GroupFixtureOptions::default());
    let transaction = fx.add_group_transaction("Live", "-262.40", "2026-12-01T12:00:00Z");
    fx.service.send_split(transaction).await.unwrap();

    let server = create_test_server_with_split_sync(fx.service.clone()).await;
    let path = "/api/v1/transactions";
    let response = get_authenticated(&server, path, &fixture_token(&fx)).await;
    let listed: Vec<serde_json::Value> = extract_json(response);
    assert_eq!(listed.len(), 1);
    assert!(listed[0].get("remaining_expenses").is_none());
}
