//! When a transaction and a provider's expense agree (#327).
//!
//! The one rule for it, used by the sync and by drift detection, so an expense the sync just
//! wrote is never reported as drifted. It compares what each person paid AND owes, not only
//! the size of their share: who paid decides who owes whom.
//!
//! | Transaction | Who paid on the provider | Expected shares |
//! | --- | --- | --- |
//! | Expense (negative, own account) | the user, all of it | each person owes their split, the user the rest |
//! | Repayment (positive, own account) | each person, their split | the user owes what was repaid |
//! | Debt (debt account, "paid by others") | the stored participants say | the stored participants, and the user owes the transaction's amount |

use std::str::FromStr;

use bigdecimal::BigDecimal;

use crate::models::debt_transaction_metadata::ExpenseParticipantInput;
use crate::services::split_provider::ExternalExpenseDetail;
use crate::services::split_sync_service::{expense_users_from_participants, shares_by_user};
use crate::types::CurrencyCode;

/// What one person paid and owes on an expense.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    pub external_user_id: String,
    pub paid: BigDecimal,
    pub owed: BigDecimal,
}

/// What MOC knows about the whole expense behind a transaction on a debt account.
#[derive(Debug, Clone)]
pub struct DebtDetails {
    pub total_cost: BigDecimal,
    /// `None` when only the user's own share was ever stored.
    pub participants: Option<Vec<ExpenseParticipantInput>>,
}

/// A transaction with its splits, seen as an expense.
pub struct LocalExpense<'a> {
    pub amount: &'a BigDecimal,
    pub currency: CurrencyCode,
    /// The other people's external ids and split amounts. The sign follows the
    /// transaction's, so only the size is read.
    pub splits: Vec<(&'a str, &'a BigDecimal)>,
    /// Set for a transaction on a debt account.
    pub debt: Option<&'a DebtDetails>,
}

impl LocalExpense<'_> {
    /// The cost of the whole expense, of which a debt transaction holds only a part.
    pub fn cost(&self) -> BigDecimal {
        match self.debt {
            Some(debt) if debt.participants.is_some() => debt.total_cost.clone(),
            _ => self.amount.abs(),
        }
    }

    /// Who should have paid and owe what, the user (`owner_id`) included.
    pub fn shares(&self, owner_id: &str) -> Vec<Share> {
        if let Some(participants) = self.debt.and_then(|debt| debt.participants.as_ref()) {
            return participant_shares(participants, &self.cost(), owner_id);
        }
        let zero = BigDecimal::from(0);
        // A debt says the opposite of a bank transaction: money out of it is a bill
        // someone else paid.
        let others_paid = (*self.amount > zero) != self.debt.is_some();
        let split_total = self.split_total();

        let mut shares: Vec<Share> = self
            .splits
            .iter()
            .map(|(id, split)| {
                let (paid, owed) = if others_paid {
                    (split.abs(), zero.clone())
                } else {
                    (zero.clone(), split.abs())
                };
                Share {
                    external_user_id: id.to_string(),
                    paid,
                    owed,
                }
            })
            .collect();
        let (paid, owed) = if others_paid {
            (zero, split_total)
        } else {
            (self.amount.abs(), self.amount.abs() - split_total)
        };
        shares.push(Share {
            external_user_id: owner_id.to_string(),
            paid,
            owed,
        });
        shares
    }

    /// Whether the provider's expense says the same: currency, cost, and what everyone
    /// paid and owes. `owner_id` is the user's own id on that provider.
    pub fn agrees_with(&self, expense: &ExternalExpenseDetail, owner_id: &str) -> bool {
        if expense.currency_code != self.currency.as_str() {
            return false;
        }
        let Some(theirs) = shares_by_user(expense.users.iter().map(|u| {
            (
                u.external_user_id.as_str(),
                u.paid_share.as_str(),
                u.owed_share.as_str(),
            )
        })) else {
            return false;
        };
        let nothing = (BigDecimal::from(0), BigDecimal::from(0));
        let on_provider = |id: &str| theirs.get(id).unwrap_or(&nothing);

        if self.debt.is_some_and(|debt| debt.participants.is_none()) {
            // The total and the payer's own share are not known here, so the expense may
            // hold more than this: only what is between the user and the payer counts.
            let net = |id: &str| {
                let (paid, owed) = on_provider(id);
                paid - owed
            };
            let zero = BigDecimal::from(0);
            let user_owes = *self.amount < zero;
            return net(owner_id) == *self.amount
                && self.split_total() == self.amount.abs()
                && self.splits.iter().all(|(id, split)| {
                    let net = net(id);
                    (net > zero) == user_owes && net.abs() >= split.abs()
                });
        }

        let cost_agrees =
            BigDecimal::from_str(expense.cost.trim()).is_ok_and(|cost| cost == self.cost());
        let shares_agree = self.shares(owner_id).iter().all(|share| {
            let (paid, owed) = on_provider(&share.external_user_id);
            *paid == share.paid && *owed == share.owed
        });
        // The participants can be older than the transaction's own figures.
        let own_share_agrees = self.debt.is_none() || {
            let (_, owed) = on_provider(owner_id);
            *owed == self.amount.abs() && *owed == self.split_total()
        };
        cost_agrees && shares_agree && own_share_agrees
    }

    fn split_total(&self) -> BigDecimal {
        self.splits.iter().map(|(_, split)| split.abs()).sum()
    }
}

/// The stored participants as a push sends them. The user may be stored without an id;
/// anyone else without one cannot be compared and is left out.
fn participant_shares(
    participants: &[ExpenseParticipantInput],
    cost: &BigDecimal,
    owner_id: &str,
) -> Vec<Share> {
    let users = expense_users_from_participants(participants, &format!("{cost:.2}"));
    let mut owner_is_named = users.iter().any(|u| u.external_user_id == owner_id);
    let number = |text: &str| BigDecimal::from_str(text.trim()).unwrap_or_default();
    users
        .into_iter()
        .filter_map(|user| {
            let external_user_id = if !user.external_user_id.is_empty() {
                user.external_user_id
            } else if !owner_is_named {
                owner_is_named = true;
                owner_id.to_string()
            } else {
                return None;
            };
            Some(Share {
                external_user_id,
                paid: number(&user.paid_share),
                owed: number(&user.owed_share),
            })
        })
        .collect()
}
