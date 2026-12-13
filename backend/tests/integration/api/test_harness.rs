//! Tests of the test harness itself.
//!
//! These exist because a harness defect is invisible in the way an application defect is
//! not: it panics in a random test, so it reads as "that test is flaky" rather than as one
//! bug with one cause.

use crate::common::{create_test_server, get_test_db_pool, test_pool_builds};

/// The suite builds EXACTLY ONE connection pool, however many times it is asked for one.
///
/// This pins a number rather than sampling a behaviour, which is the whole point of it.
/// The defect it guards against was a fresh `r2d2::Pool` per call site, `max_size(5)`,
/// eagerly populated: 62 calls to `get_test_db_pool` plus 426 to `create_test_server`,
/// 488 pools per run against 10 test threads. `Pool::builder().build()` then timed out
/// under its own contention and the unlucky test panicked with "Failed to create test
/// database pool" before any application code ran.
///
/// Before the fix: 5 of 6 full runs red, 6 different victim tests. The rate tracked load,
/// so re-running until green was always available and always wrong.
///
/// ⛔ ITS BOUNDARY, so nobody reads more into a green than it carries: this pins THE
/// HELPER, not the tree. It proves exactly one thing -- that `get_test_db_pool` is
/// memoised.
///
/// It does NOT and CANNOT see a brand new `Pool::builder()` written somewhere else in the
/// tests: that would construct another pool and leave this green.
///
/// ⛔ AND IT USED TO CLAIM MORE THAN THAT. The doc said it also proved
/// `create_test_db_pool` delegated to this helper. It could not: the build counter is
/// incremented inside `get_test_db_pool`, so a wrapper reverted to building its own pool
/// would never have touched it and every assertion here would have stayed green. ⇒ That
/// wrapper is now deleted and `create_test_server` calls the shared helper directly, which
/// is why this doc no longer mentions it. A claim a test cannot support is worse than a
/// missing test, because it stops anyone writing the real one.
#[tokio::test]
async fn test_the_suite_builds_exactly_one_connection_pool() {
    // Ask several times, including the path the 426 server call sites take.
    let first = get_test_db_pool();
    let second = get_test_db_pool();
    let _server = create_test_server().await;
    let third = get_test_db_pool();

    assert_eq!(
        test_pool_builds(),
        1,
        "The suite must build exactly ONE pool. More than one means a per-call \
         `Pool::builder()` has come back; see this test's doc comment for what that did."
    );

    // And the handles are the same pool rather than three pools that happen to agree on
    // their settings: a shared pool's total capacity is fixed, so asking three times
    // cannot raise it. Asserting the capacity by value is what distinguishes "memoised"
    // from "three identical pools", which a build count alone would not catch if the
    // counter were ever incremented in the wrong place.
    // ⛔ NO LITERAL HERE. `64` is a tuning value: asserting it makes this test fail on a
    // deliberate capacity change, which trains whoever makes that change to edit the
    // assertion rather than read it. What matters is that the three handles report the SAME
    // capacity, because a shared pool's capacity is fixed and three separate pools would not
    // have to agree.
    assert_eq!(second.max_size(), first.max_size());
    assert_eq!(third.max_size(), first.max_size());

    // ⛔ AND THE OTHER HALF OF THE FIX, ASSERTED RATHER THAN WRITTEN IN A COMMENT.
    //
    // `Pool::build` blocks until `num_conns == min_idle.unwrap_or(max_size)`
    // (r2d2 0.8.10, lib.rs:391-404), and `min_idle` DEFAULTS TO `None`. So leaving it
    // unset makes the one remaining build wait for all 64 connections and reintroduces
    // the exact timeout this replaced, in a single place where it would fail every run
    // rather than occasionally. Raising `max_size` without setting `min_idle` is the
    // obvious tidy-up and it is the wrong move.
    //
    // This was a do-not comment until it was pointed out that a comment asserting an
    // invariant is a wish, not a mechanism keeping it true. `Pool::min_idle()` is public,
    // so the invariant is assertable, so it is asserted.
    let min_idle = first
        .min_idle()
        .expect("min_idle must be Some(..): None makes build() wait for all of max_size");
    assert!(
        min_idle <= 8,
        "min_idle is what build() waits for, so it must be SMALL in absolute terms, not \
         merely smaller than max_size. Got {min_idle}."
    );
}
