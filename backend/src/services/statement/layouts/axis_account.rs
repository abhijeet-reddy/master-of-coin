//! Axis Bank accounts: `24-12-2026 UPI/SHOP NAME 000123 500.00 1,234.00`, with the withdrawals
//! before the deposits. Only the column that is used is printed.

use super::Layout;
use super::account_table::{Table, Wraps};
use crate::services::statement::{Statement, StatementBank, text::Text};

pub struct AxisAccount;

const TABLE: Table = Table {
    bank: StatementBank::AxisAccount,
    heading: &["transactiondetails", "withdrawal", "deposit", "balance"],
    date_mark: '-',
    deposits_first: false,
    wraps: Wraps::Around,
};

impl Layout for AxisAccount {
    fn bank(&self) -> StatementBank {
        TABLE.bank
    }

    fn marks(&self) -> &'static [&'static str] {
        &["axisbank", "transactiondetails", "withdrawal", "deposits"]
    }

    fn read(&self, text: &Text) -> Option<Vec<Statement>> {
        TABLE.read(text)
    }
}
