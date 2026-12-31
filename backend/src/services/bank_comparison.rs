//! Does an account's ledger agree with its bank, leaving pending payments out? (#368)
//!
//! A payment can be pending at the bank while the ledger doesn't have it, because a sync
//! returns settled transactions only. Whether the bank's balance already counts it differs
//! from bank to bank, so [`compare`] reads that off the bank's own figures and claims nothing
//! when they don't tell.

use bigdecimal::{BigDecimal, Zero};

use crate::models::bank_provider::{BankComparison, ComparisonStatus};
use crate::services::bank_provider::BankBalance;

/// A payment the bank has not settled yet.
#[derive(Debug, Clone)]
pub struct PendingAmount {
    /// Negative for money going out.
    pub amount: BigDecimal,
    /// The ledger has it already: typed in by hand, or imported while pending.
    pub in_ledger: bool,
}

/// What is known about the payments that have not settled.
#[derive(Debug)]
pub enum PendingPayments {
    /// The bank doesn't share them, or they could not be read.
    Unavailable,
    /// There are some, but not all in the currency of the balance, so they don't add up.
    OtherCurrency,
    Amounts(Vec<PendingAmount>),
}

/// Whether the bank's `current` balance already counts the pending payments.
#[derive(Debug, PartialEq, Eq)]
enum Counted {
    Yes,
    No,
    Unknown,
}

/// `available` always takes pending payments into account, and may add the overdraft. So when it
/// differs from `current` by exactly the pending payments, `current` leaves them out, and when it
/// doesn't differ, `current` has them too.
fn counted_in_current(bank: &BankBalance, pending: &BigDecimal) -> Counted {
    let Some(available) = &bank.available else {
        return Counted::Unknown;
    };
    let gap = available - &bank.current;
    let gaps = match &bank.overdraft {
        Some(overdraft) => vec![&gap - overdraft, gap],
        None => vec![gap],
    };
    match (gaps.iter().any(Zero::is_zero), gaps.contains(pending)) {
        (true, false) => Counted::Yes,
        (false, true) => Counted::No,
        _ => Counted::Unknown,
    }
}

/// Compare the ledger with the bank balance without the pending payments.
/// When those are unavailable the two balances are compared as they are.
pub fn compare(
    ledger: &BigDecimal,
    bank: &BankBalance,
    pending: &PendingPayments,
) -> BankComparison {
    let difference = &bank.current - ledger;
    let answer = |difference: &BigDecimal, status, explained| BankComparison {
        ledger: format!("{ledger:.2}"),
        difference: format!("{difference:.2}"),
        status,
        explained_by_pending: explained,
    };
    let settled = |difference: &BigDecimal| {
        let status = if difference.is_zero() {
            ComparisonStatus::InSync
        } else {
            ComparisonStatus::Different
        };
        answer(difference, status, false)
    };

    let pending = match pending {
        PendingPayments::Unavailable => return settled(&difference),
        PendingPayments::OtherCurrency => {
            return answer(&difference, ComparisonStatus::Uncertain, false);
        }
        PendingPayments::Amounts(pending) => pending,
    };
    let sum = |in_ledger: bool| -> BigDecimal {
        pending
            .iter()
            .filter(|p| p.in_ledger == in_ledger)
            .map(|p| &p.amount)
            .sum()
    };
    let (entered, missing) = (sum(true), sum(false));
    let total = &entered + &missing;
    if total.is_zero() {
        // Nothing pending, or it cancels out: both answers below are the same.
        return settled(&(difference - missing));
    }

    // What is left if the bank's balance counts the pending payments, and if it doesn't.
    let if_counted = &difference - &missing;
    let if_not = &difference + &entered;
    match counted_in_current(bank, &total) {
        Counted::No => settled(&if_not),
        // Some banks leave pending payments out of both balances. The ledger agreeing with that
        // reading, and not with this one, is reason enough to doubt it.
        Counted::Yes if if_counted.is_zero() || !if_not.is_zero() => settled(&if_counted),
        _ => answer(
            &difference,
            ComparisonStatus::Uncertain,
            if_counted.is_zero() || if_not.is_zero(),
        ),
    }
}
