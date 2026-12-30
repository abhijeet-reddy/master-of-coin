//! What a provider says is owed between the user and one friend (#328).
//!
//! Every amount here is signed the way a person's balance is in this app: positive means
//! the friend owes the user.

use std::str::FromStr;

use bigdecimal::BigDecimal;

use super::SplitProviderError;

/// What is owed in one currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrencyAmount {
    pub currency_code: String,
    pub amount: BigDecimal,
}

/// One expense, reduced to what it changed between the user and one friend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedExpense {
    pub external_expense_id: String,
    pub description: String,
    pub date: String,
    pub currency_code: String,
    pub amount: BigDecimal,
}

/// What one person paid and owes on an expense.
pub(super) struct PersonShare<'a> {
    pub user_id: &'a str,
    pub paid: &'a str,
    pub owed: &'a str,
}

/// Part of an expense that `from` owes `to`, as the provider worked it out.
pub(super) struct Repayment {
    pub from: String,
    pub to: String,
    pub amount: BigDecimal,
}

/// What an expense changed between `user_id` and `friend_id`.
///
/// Everyone owes a single payer their own share, so an expense someone else paid changes
/// nothing between the two. With several payers only the provider knows who repays whom.
pub(super) fn owed_between(
    user_id: &str,
    friend_id: &str,
    shares: &[PersonShare<'_>],
    repayments: &[Repayment],
) -> Result<BigDecimal, SplitProviderError> {
    let zero = BigDecimal::from(0);
    let mut payers = Vec::new();
    for share in shares {
        if parse_amount(share.paid)? != zero {
            payers.push(share.user_id);
        }
    }
    let owed_by = |id: &str| {
        shares
            .iter()
            .find(|share| share.user_id == id)
            .map_or(Ok(zero.clone()), |share| parse_amount(share.owed))
    };

    match payers.as_slice() {
        [] => Ok(zero),
        [payer] if *payer == user_id => owed_by(friend_id),
        [payer] if *payer == friend_id => Ok(-owed_by(user_id)?),
        [_] => Ok(zero),
        _ if repayments.is_empty() => Err(SplitProviderError::InvalidResponse(
            "Several people paid, and the provider did not say who repays whom".to_string(),
        )),
        _ => Ok(repayments
            .iter()
            .map(|r| {
                if r.from == friend_id && r.to == user_id {
                    r.amount.clone()
                } else if r.from == user_id && r.to == friend_id {
                    -r.amount.clone()
                } else {
                    zero.clone()
                }
            })
            .sum()),
    }
}

/// Read an amount a provider sent. An unreadable one is an error, never 0.
pub(super) fn parse_amount(text: &str) -> Result<BigDecimal, SplitProviderError> {
    BigDecimal::from_str(text.trim())
        .map_err(|_| SplitProviderError::InvalidResponse(format!("Not an amount: {text:.40}")))
}
