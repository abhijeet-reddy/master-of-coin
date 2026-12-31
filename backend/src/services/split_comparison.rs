//! When a transaction and a provider's expense agree (#327).
//!
//! The one rule for it, used by the sync and by drift detection, so an expense the sync just
//! wrote is never reported as drifted. It compares what each person paid AND owes, not only
//! the size of their share: who paid decides who owes whom.
//!
//! | Transaction | Who paid on the provider | Expected shares |
//! | --- | --- | --- |
//! | Expense (negative, own account) | the user, all of it | each person owes their split, the user the rest |
//! | Repayment (positive, own account) | each person, their split | the user owes the splits' total |
//! | Payment to people (#364) | the user, the splits' total | each person owes their split, the user nothing |
//! | Debt (debt account, "paid by others") | the stored participants say | the stored participants, the user owes the transaction's amount, and the split is what [`split_with_payer`] leaves of it |
//!
//! The cost of money between people, a repayment or a payment to them, is the total of its
//! splits: the rest of it belongs to nobody on the expense (#363). A push sends [`LocalExpense::cost`] and
//! [`LocalExpense::shares`] for it.
//!
//! A pull reads the same table from right to left ([`LocalExpense::figures_from`], #339).

use std::str::FromStr;

use bigdecimal::BigDecimal;

use crate::models::debt_transaction_metadata::ExpenseParticipantInput;
use crate::services::debt_split::split_with_payer;
use crate::services::split_provider::{ExternalExpenseDetail, ExternalExpenseUser};
use crate::services::split_sync_service::{expense_users_from_participants, shares_by_user};
use crate::types::{AccountType, CurrencyCode};

/// Whether a transaction is money between the user and other people, with nothing bought: it
/// came in on an account of their own, or it is a payment to somebody.
pub fn is_between_people(amount: &BigDecimal, account_type: AccountType, is_payment: bool) -> bool {
    account_type != AccountType::Debt && (is_payment || *amount > 0)
}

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

impl DebtDetails {
    /// From the `total_cost` and `expense_participants` stored for a transaction, if any.
    pub fn from_stored(stored: Option<(BigDecimal, Option<serde_json::Value>)>) -> Self {
        let (total_cost, participants) = stored.unwrap_or_default();
        Self {
            total_cost,
            participants: participants.and_then(|json| serde_json::from_value(json).ok()),
        }
    }

    /// What a provider's expense says, in the form it is stored here.
    pub fn from_expense(expense: &ExternalExpenseDetail) -> Self {
        Self {
            total_cost: number(&expense.cost),
            participants: Some(
                expense
                    .users
                    .iter()
                    .map(|user| ExpenseParticipantInput {
                        name: full_name(user),
                        external_user_id: Some(user.external_user_id.clone()),
                        paid_share: user.paid_share.clone(),
                        owed_share: user.owed_share.clone(),
                    })
                    .collect(),
            ),
        }
    }
}

/// The signed amounts a transaction takes from a provider's expense.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Figures {
    pub amount: BigDecimal,
    /// In the order of [`LocalExpense::splits`].
    pub splits: Vec<BigDecimal>,
}

/// A transaction with its splits, seen as an expense.
pub struct LocalExpense<'a> {
    pub amount: &'a BigDecimal,
    pub currency: CurrencyCode,
    /// The other people's external ids and split amounts. On a regular account the sign
    /// follows the transaction's, so only the size is read.
    pub splits: Vec<(&'a str, &'a BigDecimal)>,
    /// Set for a transaction on a debt account.
    pub debt: Option<&'a DebtDetails>,
    /// Whether it was saved as a payment between the user and other people.
    pub is_payment: bool,
}

impl LocalExpense<'_> {
    fn is_between_people(&self) -> bool {
        self.debt.is_none() && (self.is_payment || *self.amount > 0)
    }

    /// The cost of the whole expense. A debt transaction holds only a part of it, and money
    /// between people can be part of a larger payment.
    pub fn cost(&self) -> BigDecimal {
        match self.debt {
            Some(debt) if debt.participants.is_some() => debt.total_cost.clone(),
            _ if self.is_between_people() => self.split_total(),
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
            (self.cost(), self.cost() - split_total)
        };
        shares.push(Share {
            external_user_id: owner_id.to_string(),
            paid,
            owed,
        });
        shares
    }

    /// What the user should have paid and owe: of a "paid by others" expense the
    /// transaction's amount, which can be newer than the stored participants.
    pub fn own_share(&self, owner_id: &str) -> Share {
        let mut own = self
            .shares(owner_id)
            .into_iter()
            .find(|share| share.external_user_id == owner_id)
            .unwrap_or_else(|| Share {
                external_user_id: owner_id.to_string(),
                paid: BigDecimal::from(0),
                owed: BigDecimal::from(0),
            });
        if self.debt.is_some_and(|debt| debt.participants.is_some()) {
            own.owed = self.amount.abs();
        }
        own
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
            let (paid, owed) = on_provider(owner_id);
            *owed == self.amount.abs()
                && self.splits.iter().all(|(id, split)| {
                    let (payer_paid, payer_owed) = on_provider(id);
                    **split == split_with_payer(self.amount, paid, &(payer_owed - payer_paid))
                })
        };
        cost_agrees && shares_agree && own_share_agrees
    }

    /// The figures that make this transaction say what the expense says. Who paid decides
    /// the direction, so a repayment stays one.
    ///
    /// The figures are checked with [`Self::agrees_with`] before they are returned. When
    /// none can agree, the error says why, as the end of "it can't be pulled because ...".
    pub fn figures_from(
        &self,
        expense: &ExternalExpenseDetail,
        owner_id: &str,
    ) -> Result<Figures, String> {
        // A debt can be stored in ways that agree but that an expense doesn't tell apart,
        // such as one with only the user's own share.
        if self.debt.is_some() && self.agrees_with(expense, owner_id) {
            return Ok(Figures {
                amount: self.amount.clone(),
                splits: self.splits.iter().map(|(_, s)| (*s).clone()).collect(),
            });
        }
        if expense.currency_code != self.currency.as_str() {
            return Err(format!(
                "it is in {} and this transaction is in {}",
                expense.currency_code,
                self.currency.as_str()
            ));
        }

        let zero = BigDecimal::from(0);
        let theirs = shares_by_user(expense.users.iter().map(|u| {
            (
                u.external_user_id.as_str(),
                u.paid_share.as_str(),
                u.owed_share.as_str(),
            )
        }))
        .ok_or("its shares can't be read")?;
        let paid = |id: &str| theirs.get(id).map_or(&zero, |(paid, _)| paid);
        let owed = |id: &str| theirs.get(id).map_or(&zero, |(_, owed)| owed);
        let in_split = |id: &str| self.splits.iter().any(|(split_id, _)| *split_id == id);

        let user_paid = *paid(owner_id) > zero;
        let others_paid = theirs
            .iter()
            .any(|(id, (paid, _))| *id != owner_id && *paid > zero);
        if user_paid && others_paid && self.debt.is_none() {
            return Err("you and someone else both paid for it".to_string());
        }
        if !user_paid && !others_paid {
            return Err("it doesn't say who paid".to_string());
        }

        let (figures, debt) = if self.debt.is_some() {
            if !others_paid {
                return Err(
                    "you paid for it, and this transaction is one that someone else paid"
                        .to_string(),
                );
            }
            if self.splits.iter().any(|(id, _)| *paid(id) <= zero) {
                return Err("it was paid by someone who isn't on this transaction".to_string());
            }
            if *owed(owner_id) <= zero {
                return Err("you have no share in it".to_string());
            }
            let amount = -owed(owner_id);
            let splits = self
                .splits
                .iter()
                .map(|(id, _)| split_with_payer(&amount, paid(owner_id), &(owed(id) - paid(id))))
                .collect();
            (
                Figures { amount, splits },
                Some(DebtDetails::from_expense(expense)),
            )
        } else {
            if let Some(user) = expense.users.iter().find(|u| {
                let id = u.external_user_id.as_str();
                id != owner_id && theirs.contains_key(id) && !in_split(id)
            }) {
                return Err(format!(
                    "{} has a share in it and isn't in this transaction's split",
                    full_name(user)
                ));
            }
            if others_paid && self.splits.iter().any(|(id, _)| *owed(id) > zero) {
                return Err("someone else paid for it and it isn't a repayment to you".to_string());
            }
            let cost = number(&expense.cost).abs();
            // Part of this payment belongs to nobody on the expense, so the expense doesn't
            // say how much was paid.
            let is_part = self.is_between_people() && self.amount.abs() > self.split_total();
            if is_part && user_paid == (*self.amount > zero) {
                return Err(
                    "the money goes the other way in it, and it is only part of this payment"
                        .to_string(),
                );
            }
            if self.is_payment && user_paid && *owed(owner_id) > zero {
                return Err("you have a share in it, and a payment has none".to_string());
            }
            let figures = if others_paid {
                Figures {
                    amount: if is_part { self.amount.clone() } else { cost },
                    splits: self.splits.iter().map(|(id, _)| -paid(id)).collect(),
                }
            } else {
                Figures {
                    amount: if is_part { self.amount.clone() } else { -cost },
                    splits: self.splits.iter().map(|(id, _)| owed(id).clone()).collect(),
                }
            };
            (figures, None)
        };

        let pulled = LocalExpense {
            amount: &figures.amount,
            currency: self.currency,
            splits: self
                .splits
                .iter()
                .zip(&figures.splits)
                .map(|((id, _), split)| (*id, split))
                .collect(),
            debt: debt.as_ref(),
            is_payment: self.is_payment,
        };
        if !pulled.agrees_with(expense, owner_id) {
            return Err("its shares don't add up to its cost".to_string());
        }
        Ok(figures)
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

fn number(text: &str) -> BigDecimal {
    BigDecimal::from_str(text.trim()).unwrap_or_default()
}

fn full_name(user: &ExternalExpenseUser) -> String {
    format!("{} {}", user.first_name, user.last_name)
        .trim()
        .to_string()
}
