//! The shared split vector, Rust half.
//!
//! ⛔ THIS FILE AND `frontend/tests/unit/splitVector.test.ts` READ THE SAME FIXTURE:
//! `shared/test-vectors/split-shares.json`.
//!
//! The owner ruled on 2026-12-12 that the frontend calculates shares and the backend
//! validates them. That duplicates one rule across two languages on purpose, and this
//! fixture is the only thing holding the two implementations to the same numbers. Change
//! the expectations in the fixture or in neither place.
//!
//! ⇒ What THIS file asserts: what the Rust rule returns, and what the validator does with
//! the fixture's validation cases. The TypeScript side of the same fixture is asserted in
//! `frontend/tests/unit/splitVector.test.ts`.
//!
//! ⛔ IT DOES NOT TOUCH THE DATABASE. This header claimed a third assertion -- "what the
//! database gives back after a write" -- and there is no pool and no server in this file.
//! That round-trip is real but it lives in `test_split_groups.rs`
//! (`test_the_stored_rows_match_the_shared_vector`), where the fixtures exist. ⇒ The claim
//! was true of the VECTOR as a whole and false of this file, and a reader checking coverage
//! here would have found two assertions where the header promised three.

use bigdecimal::BigDecimal;
use master_of_coin_backend::models::transaction_split::validate_splits_sum;
use master_of_coin_backend::services::transaction_service::equal_member_shares;
use serde::Deserialize;
use std::str::FromStr;

#[derive(Debug, Deserialize)]
struct Vector {
    cases: Vec<ShareCase>,
    validation_cases: Vec<ValidationCase>,
}

#[derive(Debug, Deserialize)]
struct ShareCase {
    why: String,
    total: String,
    members: usize,
    shares: Vec<String>,
    payer: String,
}

#[derive(Debug, Deserialize)]
struct ValidationCase {
    why: String,
    total: String,
    splits: Vec<String>,
    accept: bool,
}

/// Loaded from the repository root so both suites read one file.
fn load() -> Vector {
    let raw = std::fs::read_to_string("../shared/test-vectors/split-shares.json")
        .or_else(|_| std::fs::read_to_string("shared/test-vectors/split-shares.json"))
        .expect("shared split vector must be readable from the backend test cwd");
    serde_json::from_str(&raw).expect("shared split vector must be valid JSON")
}

#[tokio::test]
async fn test_the_rust_rule_matches_the_shared_vector() {
    let vector = load();
    assert!(!vector.cases.is_empty(), "the fixture must not be empty");

    for case in &vector.cases {
        let total = BigDecimal::from_str(&case.total).expect("fixture total must parse");
        let shares = equal_member_shares(&total, case.members);

        let got: Vec<String> = shares
            .iter()
            .map(master_of_coin_backend::utils::decimal::money_string)
            .collect();
        assert_eq!(got, case.shares, "shares disagree for: {}", case.why);

        // The payer has NO stored row. Their portion is the remainder, and asserting it
        // here is what stops a vector pinning both implementations to a NEGATIVE payer --
        // which the first draft of this fixture did, for 0.55 across 8 members.
        let taken: BigDecimal = shares.iter().sum();
        let payer = total.abs() - taken;
        assert_eq!(
            master_of_coin_backend::utils::decimal::money_string(&payer),
            case.payer,
            "payer remainder disagrees for: {}",
            case.why
        );

        let payer_cents = (&payer * BigDecimal::from(100)).with_scale(0);
        assert!(
            payer_cents >= BigDecimal::from(0),
            "⛔ the payer's share must never be negative: {}",
            case.why
        );
    }
}

#[tokio::test]
async fn test_the_validator_matches_the_shared_vector() {
    let vector = load();
    // ⛔ A LOOP OVER A FIXTURE ARRAY IS VACUOUS IF THE ARRAY IS EMPTY.
    //
    // Its sibling above asserts `!vector.cases.is_empty()`; this one did not. Setting
    // `"validation_cases": []` ran ZERO assertions and stayed green, and no TypeScript
    // consumer reads that array, so nothing else would have noticed either.
    assert!(
        !vector.validation_cases.is_empty(),
        "the fixture must carry validation cases, or this test asserts nothing"
    );

    for case in &vector.validation_cases {
        // Exact decimals, as the DTO boundary now produces them. A fixture split of
        // "0.495" is a STRING in the vector and therefore a precise assertion, which is
        // exactly the case the validator must refuse.
        let total = BigDecimal::from_str(&case.total).expect("fixture total must parse");
        let splits: Vec<BigDecimal> = case
            .splits
            .iter()
            .map(|s| BigDecimal::from_str(s).expect("fixture split must parse"))
            .collect();

        let result = validate_splits_sum(&splits, &total);
        assert_eq!(
            result.is_ok(),
            case.accept,
            "validator disagrees for: {} (total {}, splits {:?}) -> {:?}",
            case.why,
            case.total,
            case.splits,
            result.err().map(|e| e.code.to_string())
        );
    }
}

/// ⛔ OUR money deserialiser, every arm. `utils::decimal::deserialize_money`.
///
/// The original form of this test asked what *bigdecimal's default* deserialiser does with
/// a JSON number. The answer was "accepts it, and expands the f64's exact binary value to
/// 48-55 fractional digits", which would make a `fractional_digit_count() > 2` check reject
/// **96% of ordinary money amounts** (19,200 of 20,000 sampled) from every client that sends
/// numbers — the iOS Shortcut and the agents.
///
/// ⇒ So the behaviour is OURS and explicit rather than inherited from a crate detail that
/// could change on a minor bump. This test is what makes that true, and it covers the arms
/// that nothing else reaches: `visit_i64` and `visit_u64` were exercised by **zero** tests
/// before it, and an untested visitor arm on the money path is exactly where a silent
/// default hides.
#[tokio::test]
async fn test_our_money_deserialiser_handles_every_wire_form() {
    #[derive(Debug, serde::Deserialize)]
    struct Probe {
        #[serde(deserialize_with = "master_of_coin_backend::utils::decimal::deserialize_money")]
        amount: BigDecimal,
    }

    fn parse(json: &str) -> BigDecimal {
        serde_json::from_str::<Probe>(json)
            .unwrap_or_else(|e| panic!("{json} must deserialise: {e}"))
            .amount
    }

    // A STRING is a precise assertion and survives exactly, including when it is too
    // precise -- validation refuses it rather than the deserialiser rounding it away.
    assert_eq!(parse(r#"{"amount": "25.01"}"#).to_string(), "25.01");
    assert_eq!(parse(r#"{"amount": "0.495"}"#).to_string(), "0.495");
    assert_eq!(parse(r#"{"amount": "-100.02"}"#).to_string(), "-100.02");

    // A TYPED number arrives via the shortest round-tripping form.
    assert_eq!(parse(r#"{"amount": 25.01}"#).to_string(), "25.01");
    assert_eq!(parse(r#"{"amount": 0.07}"#).to_string(), "0.07");

    // ⛔ A COMPUTED number REACHES the validator at full precision and is refused THERE,
    // not rounded here. The reason is the sum: rounding 100.00/3 to 33.33 three times gives
    // 99.99, which passes every per-share check while the payer silently absorbs 0.01.
    // Rejection forces the client -- which owns the arithmetic -- to place the remainder.
    assert_eq!(
        parse(r#"{"amount": 0.30000000000000004}"#).fractional_digit_count(),
        17
    );
    assert!(master_of_coin_backend::utils::decimal::is_finer_than_cents(
        &parse(r#"{"amount": 0.30000000000000004}"#)
    ));
    assert!(master_of_coin_backend::utils::decimal::is_finer_than_cents(
        &parse(r#"{"amount": 33.333333333333336}"#)
    ));

    // ⛔ THE ARMS NO OTHER TEST REACHES: a bare integer, signed and unsigned.
    assert_eq!(parse(r#"{"amount": 100}"#).to_string(), "100");
    assert_eq!(parse(r#"{"amount": -100}"#).to_string(), "-100");
    assert_eq!(parse(r#"{"amount": 0}"#).to_string(), "0");

    // And an integer must pass the scale check, which is why it is `> 2` and never `!= 2`.
    for json in [
        r#"{"amount": 100}"#,
        r#"{"amount": "100.00"}"#,
        r#"{"amount": 100.0}"#,
    ] {
        assert!(
            !master_of_coin_backend::utils::decimal::is_finer_than_cents(&parse(json)),
            "{json} is a round amount and must not be treated as finer than a cent"
        );
    }

    // A rejection the deserialiser itself must make: not a number at all.
    assert!(
        serde_json::from_str::<Probe>(r#"{"amount": "abc"}"#).is_err(),
        "a non-numeric string must fail to deserialise"
    );
}

// ⛔ test_the_share_rule_holds_its_invariants_over_a_range WAS HERE, AND IT WAS WRONG.
//
// It swept 1..=12 members x 0.01..20.00 and asserted four properties, one of which --
// "no member pays less than the payer" -- it asserted UNCONDITIONALLY. That is false in the
// floor band: at 0.01 across 2 members each member takes 0.00 and the payer keeps 0.01, and
// at 0.55 across 8 the members take 0.06 and the payer 0.07. The band's top is `m*m - m - 1`
// cents, so it reaches 1.31 at twelve members.
//
// ⇒ So it would have failed the first time it executed, and it never did execute: it was
// deleted by a scripted edit before this file's tests could run at all (the shared fixture
// was unreachable from the test container until the mount was added).
//
// ⛔ It was deleted rather than repaired. Its properties were already asserted by
// `test_split_groups.rs::test_equal_member_shares_properties_hold_across_a_sweep`, which
// handles the floor band correctly and records the measured boundary; repairing this one
// would have left TWO copies of a single rule, with the newer copy the one that was wrong.
// ⇒ Its only real contribution was the wider range, and that range now lives on the surviving
// sweep: 1..=12 members, 0..2000 cents, with both bounds derived from member count rather
// than hardcoded.
