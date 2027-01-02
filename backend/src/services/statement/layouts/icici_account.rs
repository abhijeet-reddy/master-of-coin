//! ICICI Bank accounts: `24-12-2026 UPI/SHOP NAME 500.00 1,234.00`, with the deposits before the
//! withdrawals. Only the column that is used is printed. The opening balance is a row, `B/F`.
//!
//! One file can hold several accounts, each with its own table and total. Some files have a
//! table and a total on every page instead, where only the first has a `B/F`.

use super::Layout;
use super::account_table::{Table, Wraps};
use crate::services::statement::{Statement, StatementBank, text::Text};

pub struct IciciAccount;

const TABLE: Table = Table {
    bank: StatementBank::IciciAccount,
    heading: &["particulars", "deposits", "withdrawals", "balance"],
    date_mark: '-',
    deposits_first: true,
    wraps: Wraps::Centred,
};

impl Layout for IciciAccount {
    fn bank(&self) -> StatementBank {
        TABLE.bank
    }

    fn marks(&self) -> &'static [&'static str] {
        &["icicibank", "particulars", "deposits", "withdrawals"]
    }

    fn read(&self, text: &Text) -> Option<Vec<Statement>> {
        TABLE.read(text)
    }
}
