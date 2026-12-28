//! The shared split rules, asserted once per rule AND once per write path (#112).
//!
//! `create_transaction` and `update_transaction` used to carry their own copy of each
//! split rule, and the copies drifted: four rules update enforced and create did not
//! surfaced in one PR. The rules now live in `services::transaction_rules` and both
//! paths call them. This file pins two things:
//!
//! 1. each rule on its own, as a plain function (the `rule_*` tests);
//! 2. each rule through BOTH endpoints (the `both_paths_*` tests), so a path that
//!    stops calling a rule fails here by name, whichever path it is.
//!
//! The table of which path applies which rule lives at the top of
//! `transaction_rules.rs`. A rule added there gets a test pair here.

use crate::common::*;
use bigdecimal::BigDecimal;
use chrono::Utc;
use diesel::prelude::*;
use master_of_coin_backend::DbPool;
use master_of_coin_backend::errors::ApiError;
use master_of_coin_backend::models::transaction::TransactionSplitInput;
use master_of_coin_backend::models::{AuthResponse, Person, TransactionSplit};
use master_of_coin_backend::schema::{transaction_splits, transactions};
use master_of_coin_backend::services::transaction_rules::{
    self as rules, MembershipCheck, WritePath,
};
use serde_json::json;
use std::str::FromStr;
use uuid::Uuid;

fn dec(value: &str) -> BigDecimal {
    BigDecimal::from_str(value).unwrap()
}

fn input(person_id: Uuid, amount: &str) -> TransactionSplitInput {
    TransactionSplitInput {
        person_id,
        amount: dec(amount),
    }
}

fn stored_row(person_id: Uuid) -> TransactionSplit {
    TransactionSplit {
        id: Uuid::new_v4(),
        transaction_id: Uuid::new_v4(),
        person_id,
        amount: dec("10.00"),
        created_at: Utc::now(),
        updated_at: Utc::now(),
        sync_skipped: false,
    }
}

fn person(id: Uuid, user_id: Uuid, name: &str) -> Person {
    Person {
        id,
        user_id,
        name: name.to_string(),
        email: None,
        phone: None,
        notes: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

fn validation_message(error: ApiError) -> String {
    match error {
        ApiError::Validation(message) => message,
        other => panic!("expected a validation error, got {other:?}"),
    }
}

// ============================================================================
// Each rule as a plain function
// ============================================================================

/// Rule: no person twice. `None` stays `None` (nothing is derived), order is kept.
#[test]
fn rule_split_shares_refuses_a_person_twice_and_keeps_order() {
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());

    assert!(rules::split_shares(None).unwrap().is_none());
    assert_eq!(rules::split_shares(Some(vec![])).unwrap(), Some(vec![]));

    let shares = rules::split_shares(Some(vec![input(b, "5.00"), input(a, "7.50")]))
        .unwrap()
        .unwrap();
    assert_eq!(shares, vec![(b, dec("5.00")), (a, dec("7.50"))]);

    let refused = rules::split_shares(Some(vec![
        input(a, "5.00"),
        input(b, "1.00"),
        input(a, "2.00"),
    ]))
    .unwrap_err();
    assert_eq!(validation_message(refused), "Duplicate person_id in splits");
}

/// Rule: every person belongs to the caller. A foreign person is a 401 (unchanged).
#[test]
fn rule_ensure_person_belongs() {
    let (owner, other) = (Uuid::new_v4(), Uuid::new_v4());
    let id = Uuid::new_v4();

    assert!(rules::ensure_person_belongs(&person(id, owner, "Mine"), owner).is_ok());
    match rules::ensure_person_belongs(&person(id, other, "Theirs"), owner) {
        Err(ApiError::Unauthorized(message)) => {
            assert_eq!(message, "Person does not belong to user")
        }
        other => panic!("expected Unauthorized, got {other:?}"),
    }
}

/// Rule: group members only, create flavour. Nothing is grandfathered.
#[test]
fn rule_membership_on_create_checks_every_row() {
    let (member, stranger_1, stranger_2) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let shares = vec![
        (stranger_2, dec("1.00")),
        (member, dec("1.00")),
        (stranger_1, dec("1.00")),
    ];

    let check = MembershipCheck::for_create(&[member], &shares);
    assert_eq!(check.strangers(), vec![stranger_2, stranger_1]);

    let all_members = MembershipCheck::for_create(&[member, stranger_1, stranger_2], &shares);
    assert!(all_members.strangers().is_empty());
}

/// Rule: group members only, update flavour, over the whole grandfathering matrix.
#[test]
fn rule_membership_on_update_grandfathers_stored_rows_only_while_the_group_is_unchanged() {
    let (member, departed, newcomer) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let stored = vec![stored_row(member), stored_row(departed)];

    // Same group, rows resent: the departed member's stored row is grandfathered, the
    // newcomer is not.
    let resent = MembershipCheck::for_update(
        &[member],
        Some(vec![member, departed, newcomer]),
        &stored,
        false,
    );
    assert_eq!(resent.strangers(), vec![newcomer]);

    // Same group, no `splits` sent: nothing to check.
    let untouched = MembershipCheck::for_update(&[member], None, &stored, false);
    assert!(untouched.strangers().is_empty());

    // Group changes, no `splits` sent: the STORED rows are checked, none exempt (#120).
    let relabel = MembershipCheck::for_update(&[member], None, &stored, true);
    assert_eq!(relabel.strangers(), vec![departed]);

    // Group changes, rows resent: every row must be a member.
    let resent_on_change =
        MembershipCheck::for_update(&[member], Some(vec![departed, member]), &stored, true);
    assert_eq!(resent_on_change.strangers(), vec![departed]);
}

/// The three refusal texts, pinned word for word: moving the rule must not reword it.
#[test]
fn rule_membership_refusal_is_worded_per_path() {
    let names = vec!["Asha".to_string(), "Ravi".to_string()];

    assert_eq!(
        rules::stranger_message(&names, WritePath::Create),
        "These people are not members of the split group: Asha, Ravi. Add them to the \
         group, or omit the group, before splitting with them."
    );
    assert_eq!(
        rules::stranger_message(
            &names,
            WritePath::Update {
                group_changes: false
            }
        ),
        "These people are not members of the split group: Asha, Ravi. Add them to the \
         group, or clear the group, before splitting with them."
    );
    assert_eq!(
        rules::stranger_message(
            &names,
            WritePath::Update {
                group_changes: true
            }
        ),
        "These people are not members of the split group: Asha, Ravi. Add them to the \
         group, or remove their shares, before filing this transaction under it."
    );

    let check = MembershipCheck::for_create(&[], &[]);
    assert_eq!(
        validation_message(check.refusal(&names)),
        rules::stranger_message(&names, WritePath::Create)
    );
}

/// A refusal names people, never their ids, even when the record cannot be read.
#[test]
fn rule_stranger_name_never_shows_an_id() {
    let (id, owner) = (Uuid::new_v4(), Uuid::new_v4());
    assert_eq!(
        rules::stranger_name(Ok(person(id, owner, "Asha")), id, owner).unwrap(),
        "Asha"
    );
    let unreadable =
        rules::stranger_name(Err(ApiError::NotFound("gone".into())), id, owner).unwrap();
    assert_eq!(unreadable, "someone no longer in your people list");
    assert!(!unreadable.contains(&id.to_string()));
}

/// A refusal never names a person the caller does not own (#174).
#[test]
fn rule_stranger_name_refuses_another_users_person() {
    let (id, owner, caller) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    match rules::stranger_name(Ok(person(id, owner, "Secret Bob Surname")), id, caller) {
        Err(ApiError::Unauthorized(message)) => {
            assert_eq!(message, "Person does not belong to user")
        }
        other => panic!("expected Unauthorized, got {other:?}"),
    }
}

/// Rule: a share's stored sign follows the transaction's direction, whatever sign the
/// caller sent.
#[test]
fn rule_signed_share_follows_the_direction() {
    for sent in ["12.34", "-12.34"] {
        assert_eq!(
            rules::signed_share(&dec("-50.00"), &dec(sent)),
            dec("12.34")
        );
        assert_eq!(
            rules::signed_share(&dec("50.00"), &dec(sent)),
            dec("-12.34")
        );
    }
}

/// Rule: shares fit the amount, in whole cents.
#[test]
fn rule_check_split_sum() {
    assert!(rules::check_split_sum(&[dec("30.00"), dec("30.00")], &dec("-60.00")).is_ok());
    assert!(rules::check_split_sum(&[], &dec("-60.00")).is_ok());

    let over = rules::check_split_sum(&[dec("40.00"), dec("30.00")], &dec("-60.00"));
    assert!(matches!(over, Err(ApiError::Validation(_))), "{over:?}");

    let fine = rules::check_split_sum(&[dec("10.005")], &dec("-60.00"));
    assert!(matches!(fine, Err(ApiError::Validation(_))), "{fine:?}");
}

// ============================================================================
// Each rule through both write paths
// ============================================================================

struct Ctx {
    server: axum_test::TestServer,
    token: String,
    pool: DbPool,
    account_id: Uuid,
    /// people[0..2] are in `group`, people[2] is not.
    people: Vec<Uuid>,
    group: Uuid,
    _cleanup: UserCleanup,
}

async fn register(server: &axum_test::TestServer, label: &str) -> AuthResponse {
    let stamp = Utc::now().timestamp_nanos_opt().unwrap();
    register_test_user(
        server,
        &format!("rules_{label}_{stamp}"),
        &format!("rules_{label}_{stamp}@example.com"),
        "SecurePass123!",
        "Rules User",
    )
    .await
}

async fn setup(label: &str) -> Ctx {
    let server = create_test_server().await;
    let pool = get_test_db_pool();
    let auth = register(&server, label).await;
    let account = create_test_account(&server, &auth.token, "Rules Account").await;

    let mut people = Vec::new();
    for name in ["Asha", "Ravi", "Outsider"] {
        people.push(create_test_person(&server, &auth.token, name).await.id);
    }
    let group: serde_json::Value = extract_json(
        post_authenticated(
            &server,
            "/api/v1/split-groups",
            &auth.token,
            &json!({"name": "Flat", "person_ids": [people[0], people[1]]}),
        )
        .await,
    );

    Ctx {
        server,
        token: auth.token,
        pool: pool.clone(),
        account_id: account.id,
        people,
        group: Uuid::parse_str(group["id"].as_str().unwrap()).unwrap(),
        _cleanup: UserCleanup {
            pool,
            user_id: auth.user.id,
        },
    }
}

impl Ctx {
    async fn create(&self, extra: serde_json::Value) -> axum_test::TestResponse {
        let mut body = json!({
            "account_id": self.account_id,
            "title": "Rules",
            "amount": -60.00,
            "date": "2026-12-01T12:00:00Z",
            "skip_split_sync": true,
        });
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        post_authenticated(&self.server, "/api/v1/transactions", &self.token, &body).await
    }

    /// A stored transaction to edit: -60.00 split 20.00 with people[0].
    async fn stored(&self, title: &str, group: bool) -> Uuid {
        let mut extra = json!({
            "title": title,
            "splits": [{"person_id": self.people[0], "amount": 20.00}],
        });
        if group {
            extra["split_group_id"] = json!(self.group);
        }
        let response = self.create(extra).await;
        assert_status(&response, 201);
        let body: serde_json::Value = extract_json(response);
        Uuid::parse_str(body["id"].as_str().unwrap()).unwrap()
    }

    async fn update(&self, id: Uuid, body: serde_json::Value) -> axum_test::TestResponse {
        put_authenticated(
            &self.server,
            &format!("/api/v1/transactions/{id}"),
            &self.token,
            &body,
        )
        .await
    }

    fn titled(&self, title: &str) -> i64 {
        let mut conn = self.pool.get().unwrap();
        transactions::table
            .filter(transactions::title.eq(title))
            .count()
            .get_result(&mut conn)
            .unwrap()
    }

    fn splits(&self, id: Uuid) -> Vec<(Uuid, BigDecimal)> {
        let mut conn = self.pool.get().unwrap();
        let mut rows = transaction_splits::table
            .filter(transaction_splits::transaction_id.eq(id))
            .select((transaction_splits::person_id, transaction_splits::amount))
            .load::<(Uuid, BigDecimal)>(&mut conn)
            .unwrap();
        rows.sort();
        rows
    }
}

fn title_of(prefix: &str) -> String {
    format!("{prefix} {}", Uuid::new_v4())
}

/// No person twice: 422 on create and on update, and neither writes anything.
#[tokio::test]
async fn both_paths_refuse_a_person_twice() {
    let ctx = setup("dup").await;
    let twice = json!([
        {"person_id": ctx.people[0], "amount": 10.00},
        {"person_id": ctx.people[0], "amount": 5.00},
    ]);

    let title = title_of("dup create");
    let created = ctx.create(json!({"title": title, "splits": twice})).await;
    assert_status(&created, 422);
    assert!(created.text().contains("Duplicate person_id in splits"));
    assert_eq!(ctx.titled(&title), 0, "a refused create must store nothing");

    let id = ctx.stored(&title_of("dup update"), false).await;
    let before = ctx.splits(id);
    let renamed = title_of("dup renamed");
    let updated = ctx
        .update(id, json!({"title": renamed, "splits": twice}))
        .await;
    assert_status(&updated, 422);
    assert!(updated.text().contains("Duplicate person_id in splits"));
    assert_eq!(
        ctx.splits(id),
        before,
        "a refused update must change nothing"
    );
    assert_eq!(ctx.titled(&renamed), 0, "the title edit must roll back too");
}

/// Every person is the caller's: 401 on create and on update, nothing written.
#[tokio::test]
async fn both_paths_refuse_another_users_person() {
    let ctx = setup("foreign").await;
    let stranger_auth = register(&ctx.server, "foreign_other").await;
    let _stranger_cleanup = UserCleanup {
        pool: ctx.pool.clone(),
        user_id: stranger_auth.user.id,
    };
    let foreign = create_test_person(&ctx.server, &stranger_auth.token, "Not yours")
        .await
        .id;
    let splits = json!([{"person_id": foreign, "amount": 10.00}]);

    let title = title_of("foreign create");
    let created = ctx.create(json!({"title": title, "splits": splits})).await;
    assert_status(&created, 401);
    assert!(created.text().contains("Person does not belong to user"));
    assert_eq!(ctx.titled(&title), 0);

    let id = ctx.stored(&title_of("foreign update"), false).await;
    let before = ctx.splits(id);
    let updated = ctx.update(id, json!({"splits": splits})).await;
    assert_status(&updated, 401);
    assert!(updated.text().contains("Person does not belong to user"));
    assert_eq!(ctx.splits(id), before);
}

/// Another user's person under a split group: the same 401 as without one, on both
/// paths, and the body never carries that person's name (#174).
#[tokio::test]
async fn both_paths_never_name_another_users_person_under_a_group() {
    const SECRET: &str = "Secret Bob Surname";
    let ctx = setup("foreignname").await;
    let other = register(&ctx.server, "foreignname_other").await;
    let _other_cleanup = UserCleanup {
        pool: ctx.pool.clone(),
        user_id: other.user.id,
    };
    let foreign = create_test_person(&ctx.server, &other.token, SECRET)
        .await
        .id;
    let only_foreign = json!([{"person_id": foreign, "amount": 10.00}]);
    // The caller's own non-member first: naming them must not let the foreign one through.
    let mixed = json!([
        {"person_id": ctx.people[2], "amount": 10.00},
        {"person_id": foreign, "amount": 10.00},
    ]);

    let grouped = ctx.stored(&title_of("foreign name grouped"), true).await;
    let ungrouped = ctx.stored(&title_of("foreign name ungrouped"), false).await;
    let before = (ctx.splits(grouped), ctx.splits(ungrouped));

    for splits in [only_foreign, mixed] {
        let filed = json!({"split_group_id": ctx.group, "splits": splits});
        let responses = [
            ("create", ctx.create(filed.clone()).await),
            (
                "update, group left alone",
                ctx.update(grouped, json!({"splits": splits})).await,
            ),
            (
                "update, group newly assigned",
                ctx.update(ungrouped, filed).await,
            ),
        ];
        for (path, response) in responses {
            let body = response.text();
            assert!(!body.contains(SECRET), "{path} leaked the name: {body}");
            assert_status(&response, 401);
            assert!(
                body.contains("Person does not belong to user"),
                "{path}: {body}"
            );
        }
    }
    assert_eq!((ctx.splits(grouped), ctx.splits(ungrouped)), before);
}

/// The group belongs to the caller: 403 on create and on update.
#[tokio::test]
async fn both_paths_refuse_another_users_group() {
    let ctx = setup("foreigngroup").await;
    let other = register(&ctx.server, "foreigngroup_other").await;
    let _other_cleanup = UserCleanup {
        pool: ctx.pool.clone(),
        user_id: other.user.id,
    };
    let theirs = create_test_person(&ctx.server, &other.token, "Theirs")
        .await
        .id;
    let group: serde_json::Value = extract_json(
        post_authenticated(
            &ctx.server,
            "/api/v1/split-groups",
            &other.token,
            &json!({"name": "Theirs", "person_ids": [theirs]}),
        )
        .await,
    );
    let their_group = group["id"].as_str().unwrap().to_string();

    let title = title_of("foreign group create");
    let created = ctx
        .create(json!({"title": title, "split_group_id": their_group}))
        .await;
    assert_status(&created, 403);
    assert_eq!(ctx.titled(&title), 0);

    let id = ctx.stored(&title_of("foreign group update"), false).await;
    let updated = ctx.update(id, json!({"split_group_id": their_group})).await;
    assert_status(&updated, 403);
}

/// Group members only: 422 on both, each with its own advice, nothing written.
#[tokio::test]
async fn both_paths_refuse_a_non_member_with_their_own_wording() {
    let ctx = setup("member").await;
    let with_outsider = json!([
        {"person_id": ctx.people[0], "amount": 10.00},
        {"person_id": ctx.people[2], "amount": 10.00},
    ]);

    let title = title_of("member create");
    let created = ctx
        .create(json!({"title": title, "split_group_id": ctx.group, "splits": with_outsider}))
        .await;
    assert_status(&created, 422);
    assert!(
        created.text().contains(&rules::stranger_message(
            &["Outsider".to_string()],
            WritePath::Create
        )),
        "{}",
        created.text()
    );
    assert_eq!(ctx.titled(&title), 0);

    // Same group resent: the "clear the group" wording.
    let id = ctx.stored(&title_of("member update"), true).await;
    let before = ctx.splits(id);
    let updated = ctx
        .update(
            id,
            json!({"split_group_id": ctx.group, "splits": with_outsider}),
        )
        .await;
    assert_status(&updated, 422);
    assert!(
        updated.text().contains(&rules::stranger_message(
            &["Outsider".to_string()],
            WritePath::Update {
                group_changes: false
            }
        )),
        "{}",
        updated.text()
    );
    assert_eq!(ctx.splits(id), before);

    // Group newly assigned: the "remove their shares" wording.
    let free = ctx.stored(&title_of("member assign"), false).await;
    let assigned = ctx
        .update(
            free,
            json!({"split_group_id": ctx.group, "splits": with_outsider}),
        )
        .await;
    assert_status(&assigned, 422);
    assert!(
        assigned.text().contains(&rules::stranger_message(
            &["Outsider".to_string()],
            WritePath::Update {
                group_changes: true
            }
        )),
        "{}",
        assigned.text()
    );
}

/// Shares fit the amount: 422 on both, nothing written.
#[tokio::test]
async fn both_paths_refuse_shares_above_the_amount() {
    let ctx = setup("sum").await;
    let too_much = json!([
        {"person_id": ctx.people[0], "amount": 40.00},
        {"person_id": ctx.people[1], "amount": 30.00},
    ]);

    let title = title_of("sum create");
    let created = ctx
        .create(json!({"title": title, "splits": too_much}))
        .await;
    assert_status(&created, 422);
    assert_eq!(ctx.titled(&title), 0);

    let id = ctx.stored(&title_of("sum update"), false).await;
    let before = ctx.splits(id);
    let updated = ctx.update(id, json!({"splits": too_much})).await;
    assert_status(&updated, 422);
    assert_eq!(ctx.splits(id), before);
}

/// The share sign follows the direction on both paths: an expense stores positive
/// shares, income stores negative ones, whatever sign the caller sent.
#[tokio::test]
async fn both_paths_sign_shares_by_direction() {
    let ctx = setup("sign").await;
    let person = ctx.people[0];

    let response = ctx
        .create(json!({
            "title": title_of("sign income"),
            "amount": 60.00,
            "splits": [{"person_id": person, "amount": 20.00}],
        }))
        .await;
    assert_status(&response, 201);
    let income: serde_json::Value = extract_json(response);
    let income_id = Uuid::parse_str(income["id"].as_str().unwrap()).unwrap();
    assert_eq!(ctx.splits(income_id), vec![(person, dec("-20.00"))]);

    let expense_id = ctx.stored(&title_of("sign expense"), false).await;
    assert_eq!(ctx.splits(expense_id), vec![(person, dec("20.00"))]);

    // Update flips the direction and resends the share: the sign follows the edited
    // amount.
    let flipped = ctx
        .update(
            expense_id,
            json!({"amount": 60.00, "splits": [{"person_id": person, "amount": 25.00}]}),
        )
        .await;
    assert_status(&flipped, 200);
    assert_eq!(ctx.splits(expense_id), vec![(person, dec("-25.00"))]);

    let back = ctx
        .update(
            income_id,
            json!({"amount": -60.00, "splits": [{"person_id": person, "amount": 25.00}]}),
        )
        .await;
    assert_status(&back, 200);
    assert_eq!(ctx.splits(income_id), vec![(person, dec("25.00"))]);
}
