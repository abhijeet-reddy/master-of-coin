//! Reads bank statements in PDF form: credit cards (#444) and bank accounts (#446).
//!
//! - [`text`] turns the PDF into lines of text, in reading order.
//! - [`layouts`] has one reader per bank layout. A new bank is a new file there.
//! - [`isolated`] runs both in a short-lived process of their own, because an uploaded PDF
//!   is not to be trusted with the server's memory or time.
//!
//! Nothing in here logs: not the text, not the password.

use bigdecimal::BigDecimal;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::CurrencyCode;

pub mod command;
pub mod isolated;
pub mod layouts;
pub mod parse;
pub mod text;

/// The statements MOC can read, by who issues them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementBank {
    AmexIndia,
    AxisAccount,
    Hdfc,
    HdfcAccount,
    Icici,
    IciciAccount,
    Indusind,
    SbiCard,
    YesBank,
}

/// What a statement is about, which decides what its balances mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementKind {
    /// Balances are what is owed.
    Card,
    /// Balances are what is there.
    Account,
}

impl StatementBank {
    /// Every supported bank, in the order they are listed to people.
    pub const ALL: [StatementBank; 9] = [
        StatementBank::AmexIndia,
        StatementBank::AxisAccount,
        StatementBank::Hdfc,
        StatementBank::HdfcAccount,
        StatementBank::Icici,
        StatementBank::IciciAccount,
        StatementBank::Indusind,
        StatementBank::SbiCard,
        StatementBank::YesBank,
    ];

    pub fn name(self) -> &'static str {
        match self {
            StatementBank::AmexIndia => "American Express India",
            StatementBank::AxisAccount => "Axis Bank account",
            StatementBank::Hdfc => "HDFC Bank",
            StatementBank::HdfcAccount => "HDFC Bank account",
            StatementBank::Icici => "ICICI Bank",
            StatementBank::IciciAccount => "ICICI Bank account",
            StatementBank::Indusind => "IndusInd Bank",
            StatementBank::SbiCard => "SBI Card",
            StatementBank::YesBank => "Yes Bank",
        }
    }

    pub fn kind(self) -> StatementKind {
        match self {
            StatementBank::AxisAccount
            | StatementBank::HdfcAccount
            | StatementBank::IciciAccount => StatementKind::Account,
            StatementBank::AmexIndia
            | StatementBank::Hdfc
            | StatementBank::Icici
            | StatementBank::Indusind
            | StatementBank::SbiCard
            | StatementBank::YesBank => StatementKind::Card,
        }
    }
}

/// One line of a statement. Money out is negative, as everywhere in MOC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementRow {
    pub date: NaiveDate,
    pub title: String,
    pub amount: BigDecimal,
    /// The balance printed after it. Card statements have none.
    pub balance: Option<BigDecimal>,
}

/// What the statement says it adds up to. A figure it doesn't print is `None`.
///
/// Credits and debits are both positive. On a card the balances are what is owed, so
/// `opening - credits + debits = closing`. In an account it is the other way round.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementTotals {
    pub opening: Option<BigDecimal>,
    pub credits: Option<BigDecimal>,
    pub debits: Option<BigDecimal>,
    pub closing: Option<BigDecimal>,
}

/// A statement as its layout reader understood it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Statement {
    pub bank: StatementBank,
    /// The last digits of the account number, to tell the accounts in one file apart.
    pub account: Option<String>,
    pub currency: CurrencyCode,
    /// First day of the statement period, where it is printed.
    pub from: Option<NaiveDate>,
    /// Last day of the period, or the statement date.
    pub to: NaiveDate,
    pub rows: Vec<StatementRow>,
    pub totals: StatementTotals,
}

/// The rows against the totals the statement prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum BalanceCheck {
    AddsUp,
    /// What the rows give, less what is printed. A figure that isn't printed is `None`.
    Differs {
        closing: BigDecimal,
        credits: Option<BigDecimal>,
        debits: Option<BigDecimal>,
        /// The rows, counted from 1, whose balance doesn't follow from the one before.
        rows: Vec<usize>,
    },
    /// The statement prints too little to compare with.
    NotPrinted,
}

impl Statement {
    /// Everything that came in, as a positive figure.
    pub fn credits_read(&self) -> BigDecimal {
        self.sum(|a| *a > 0)
    }

    /// Everything that went out, as a positive figure.
    pub fn debits_read(&self) -> BigDecimal {
        -self.sum(|a| *a < 0)
    }

    fn sum(&self, counts: impl Fn(&BigDecimal) -> bool) -> BigDecimal {
        self.rows
            .iter()
            .map(|r| &r.amount)
            .filter(|a| counts(a))
            .sum()
    }

    /// A row that is missing or misread shows here, also when the totals happen to agree.
    fn rows_off(&self) -> Vec<usize> {
        let mut before = self.totals.opening.as_ref();
        let mut off = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            if let (Some(before), Some(after)) = (before, &row.balance)
                && before + &row.amount != *after
            {
                off.push(i + 1);
            }
            before = row.balance.as_ref();
        }
        off
    }

    pub fn check(&self) -> BalanceCheck {
        let (Some(opening), Some(closing)) = (&self.totals.opening, &self.totals.closing) else {
            return BalanceCheck::NotPrinted;
        };
        let zero = BigDecimal::from(0);
        let (came_in, went_out) = (self.credits_read(), self.debits_read());
        let (off, rounded) = match self.bank.kind() {
            StatementKind::Card => {
                let off = opening - &came_in + &went_out - closing;
                // Some banks round the amount due to the rupee, so less than one is not a
                // missing row.
                let rounded = closing.is_integer() && off.abs() < 1;
                (off, rounded)
            }
            StatementKind::Account => (opening + &came_in - &went_out - closing, false),
        };
        let rows = self.rows_off();
        let credits = self.totals.credits.as_ref().map(|c| came_in - c);
        let debits = self.totals.debits.as_ref().map(|d| went_out - d);
        // A purchase and its refund can both be missing without moving the closing balance.
        let moved = [&credits, &debits]
            .into_iter()
            .flatten()
            .any(|d| *d != zero);
        if (off == zero || rounded) && !moved && rows.is_empty() {
            BalanceCheck::AddsUp
        } else {
            BalanceCheck::Differs {
                closing: off,
                credits,
                debits,
                rows,
            }
        }
    }
}

/// Why a file could not be read. The messages are shown to people.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum StatementError {
    #[error("This PDF is locked. Enter its password to open it.")]
    Locked,
    #[error("That password didn't open the file.")]
    WrongPassword,
    #[error("This file is damaged or isn't a PDF.")]
    Damaged,
    #[error("This PDF has {found} pages. A statement can have up to {max}.")]
    TooManyPages { found: usize, max: usize },
    #[error("This PDF has no text in it. Scanned or photographed statements can't be read.")]
    NoText,
    #[error("MOC doesn't recognise this statement.")]
    NotRecognised,
    /// It is that bank's statement, but the parts the reader needs aren't where it looks.
    #[error("This looks like a statement from {}, but its layout is new to MOC.", bank.name())]
    NewLayout { bank: StatementBank },
    /// The person chose this bank, and the file isn't one of its statements.
    #[error("This doesn't look like a statement from {}.", bank.name())]
    NotThisBank { bank: StatementBank },
    #[error("This PDF is too large or too complex to read.")]
    TooComplex,
    #[error("MOC is busy reading another statement. Try again in a moment.")]
    Busy,
}

/// Read a PDF statement, or several when the file holds several accounts. `bank` skips the
/// recognition when a person chose the bank.
///
/// Runs in this process: the server goes through [`isolated::read`].
pub fn read(
    pdf: Vec<u8>,
    password: Option<&str>,
    bank: Option<StatementBank>,
) -> Result<Vec<Statement>, StatementError> {
    layouts::read(&text::extract(pdf, password)?, bank)
}
