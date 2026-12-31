//! BigDecimal helpers.
//!
//! Replaces the lossy `to_string().parse::<f64>().unwrap_or(0.0)` pattern, which
//! silently reported a zero balance or percentage when conversion failed.

use bigdecimal::{BigDecimal, ToPrimitive, Zero};
use serde::Deserialize;

use crate::errors::ApiError;

/// Convert a BigDecimal to f64, failing loudly instead of returning 0.0.
pub fn to_f64(value: &BigDecimal) -> Result<f64, ApiError> {
    match value.to_f64() {
        Some(v) if v.is_finite() => Ok(v),
        _ => {
            tracing::error!("BigDecimal {} is not representable as f64", value);
            Err(ApiError::Internal)
        }
    }
}

/// Convert an f64 request value to BigDecimal via its decimal string form.
pub fn from_f64(value: f64) -> Result<BigDecimal, ApiError> {
    use std::str::FromStr;
    if !value.is_finite() {
        return Err(ApiError::Validation(
            "Amount must be a finite number".into(),
        ));
    }
    BigDecimal::from_str(&value.to_string())
        .map_err(|_| ApiError::Validation("Invalid amount".into()))
}

/// Round to 2 decimal places and format as a string (monetary display value).
/// Always two decimals, including zero ("0.00"), which bigdecimal would
/// otherwise print as "0".
pub fn money_string(value: &BigDecimal) -> String {
    let rounded = value.with_scale_round(2, bigdecimal::RoundingMode::HalfUp);
    if rounded.is_zero() {
        return "0.00".to_string();
    }
    rounded.to_string()
}

/// Every digit and no trailing zeros, never in exponent form: `62.5`, `0.015`, `40`.
pub fn plain_string(value: &BigDecimal) -> String {
    value.normalized().to_plain_string()
}

/// Deserialise a money field from EITHER a JSON string or a JSON number.
///
/// ⛔ A STRING IS A PRECISE ASSERTION; A NUMBER IS AN APPROXIMATION. The two forms are
/// treated differently because they mean different things, and treating them identically is
/// what would be inconsistent.
///
/// - **string** — parsed exactly, `"0.495"` stays `0.495`. The client deliberately said
///   three decimals, so validation rejects it with an error rather than guessing.
/// - **number** — routed through `from_f64`, whose `f64::to_string()` emits the shortest
///   round-tripping form, so `0.07000000000000000666…` becomes `"0.07"`. A TYPED value
///   therefore arrives at 2dp; a COMPUTED one has no short form and is refused.
///
/// Measured, which is why this exists: bigdecimal's own number deserialiser expands the
/// f64's exact binary value, so `fractional_digit_count() > 2` would reject **96% of
/// ordinary money amounts** (19,200 of 20,000 sampled) from every client that sends
/// numbers — the iOS Shortcut and the agents. Routing through `from_f64`, whose
/// `f64::to_string()` yields the shortest round-tripping form, gives `25.01` rather than
/// `25.010000000000001563…` and rejects 0 of the same 20,000.
///
/// ⛔ A value from float ARITHMETIC is REJECTED, not rounded, because splits are a SET with
/// a sum invariant: rounding each member here would produce shares that are individually
/// valid and collectively short of the total, with the payer silently absorbing the
/// difference. See `visit_f64` for the worked case. Clients that compute an amount must
/// round before sending, agents included.
///
/// ⇒ The point of normalising HERE is that after it, **the validated value IS the stored
/// value.** That gap is what produced both money bugs: a sum compared as `f64` while
/// Postgres stored rounded values.
pub fn deserialize_money<'de, D>(deserializer: D) -> Result<BigDecimal, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};
    use std::fmt;
    use std::str::FromStr;

    struct MoneyVisitor;

    impl<'de> Visitor<'de> for MoneyVisitor {
        type Value = BigDecimal;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a monetary amount as a decimal string or a number")
        }

        /// Exact. A too-precise string is passed through for validation to refuse.
        fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
            BigDecimal::from_str(value.trim())
                .map_err(|_| E::custom(format!("'{value}' is not a valid amount")))
        }

        /// ⛔ A COMPUTED NUMBER IS REJECTED, NOT ROUNDED — AND THE REASON IS THE SUM.
        ///
        /// `from_f64` goes via `f64::to_string()`, the shortest representation that
        /// round-trips, so a TYPED `25.01` arrives as `"25.01"` and a typed `0.07` as
        /// `"0.07"`. A COMPUTED value has no short form: `0.1 + 0.2` stringifies to all 17
        /// digits and `100.0 / 3.0` to 15, and both are refused by the scale check.
        ///
        /// ⇒ The tempting alternative is to round a computed value to 2dp here, on the
        /// grounds that a JSON number is an approximation and `0.30000000000000004` is an
        /// artefact rather than a client asserting seventeen decimals. **That reasoning is
        /// correct for a STANDALONE amount and WRONG for A SET**, which is what splits are:
        ///
        /// ```text
        ///   Intent: three people split 100.00 among THEMSELVES; the payer owes nothing.
        ///   rounded here -> 3 x 33.33 = 99.99  -> payer owes 0.01   WRONG, and silent
        ///   rejected     -> client rounds deliberately,
        ///                   33.34 + 33.33 + 33.33 = 100.00 -> payer owes 0.00   correct
        /// ```
        ///
        /// ⛔ The ledger still BALANCES either way — the payer's portion is computed as the
        /// remainder (`split_sync_service.rs`: `payer_owed = abs_amount - total_split`), so
        /// nothing is lost. **The defect is MISALLOCATION, not loss: the question is who owes
        /// the cent.** Above, a payer who owes nothing is billed 0.01 and the sum check
        /// cannot see it, because every share is 2dp and the total is under the amount.
        ///
        /// ⇒ And it inverts the owner's rule that **the logger pays the least**
        /// (`PRINCIPLES.md` #3): rounding members DOWN moves the remainder onto the payer, so
        /// the payer ends up paying more than a member. Swept over 0.01–20.00 x 1–8 members,
        /// that happens in **roughly a third of cases — 5,287 of 16,000 (33.0%) when the
        /// share is computed in euros and rounded, 5,133 (32.1%) when computed in cents.**
        /// ⛔ Cite the method with the figure or not at all: a third variant using
        /// `toFixed(2)` gives 38.3%, so the number is model-dependent across six points while
        /// the worked case above is exact.
        ///
        /// Rejection is the only form that forces the remainder to be placed deliberately, by
        /// whoever knows the total — the client, which owns the arithmetic.
        ///
        /// A too-precise STRING is refused for a different reason: there the client made a
        /// claim rather than a computation, and three decimals is a mistake worth naming.
        ///
        /// ⇒ Consequence, chosen rather than discovered: a client that COMPUTES an amount
        /// must round before sending. That includes the agents writing split rows through
        /// the API, and it is the price of the remainder landing deliberately.
        ///
        /// ⛔ THIS FUNCTION WAS DELETED ONCE, ON 2026-12-12, AND THE DOC YOU ARE READING
        /// SURVIVED IT — orphaned onto `visit_i64` below, where it described behaviour no
        /// code implemented. The suite went from green to **117 failures, 98 of them one
        /// status mismatch**, because every JSON float then fell through to serde's default
        /// `invalid_type` and `-1.0` — exact, 1dp, legitimate — was refused with a 422.
        /// ⇒ A comment is not an implementation. If you are reading this doc, check the
        /// function it is attached to is still `visit_f64`.
        fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
            // Exact, via the shortest round-tripping decimal string. A TYPED amount lands at
            // 2dp and passes; a COMPUTED one keeps all 17 digits and is refused by
            // `is_finer_than_cents` at validation — NOT here, so the error names the real
            // problem (too many decimals) instead of "not a number".
            from_f64(value).map_err(|_| E::custom(format!("{value} is not a valid amount")))
        }

        /// A bare integer (`100`, `-100`, `0`) is already exact; there is nothing to convert.
        fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
            Ok(BigDecimal::from(value))
        }

        /// serde_json routes non-negative integers here, not to `visit_i64`.
        fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
            Ok(BigDecimal::from(value))
        }
    }

    deserializer.deserialize_any(MoneyVisitor)
}

/// `Option<BigDecimal>` form of [`deserialize_money`], for PATCH-style DTOs.
pub fn deserialize_money_opt<'de, D>(deserializer: D) -> Result<Option<BigDecimal>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(serde::Deserialize)]
    struct Wrap(#[serde(deserialize_with = "deserialize_money")] BigDecimal);

    Ok(Option::<Wrap>::deserialize(deserializer)?.map(|w| w.0))
}

/// More than two decimal places, i.e. finer than a cent.
///
/// ⛔ `fractional_digit_count()` IS THE PUBLIC ACCESSOR — `scale()` is a private field in
/// bigdecimal 0.4.10 and does not compile. And the count is **negative** for an
/// integer-valued decimal (`"100.00"` sent as a number yields 0, bigdecimal's own number
/// path yields -2), so the comparison must be `> 2`. A `!= 2` form would reject every round
/// amount.
pub fn is_finer_than_cents(value: &BigDecimal) -> bool {
    value.fractional_digit_count() > 2
}
