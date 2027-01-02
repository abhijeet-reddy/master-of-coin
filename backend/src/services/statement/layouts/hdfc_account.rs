//! HDFC Bank accounts: `24/12/2026 UPI-SHOP NAME 500.00 0.00 1,234.00`, with the withdrawals
//! before the deposits and both printed. The rest of a narration is on the lines below.

use super::Layout;
use super::account_table::Table;
use crate::services::statement::{Statement, StatementBank, text::Text};

pub struct HdfcAccount;

const TABLE: Table = Table {
    bank: StatementBank::HdfcAccount,
    heading: &["narration", "withdrawal", "deposit", "closingbalance"],
    date_mark: '/',
    deposits_first: false,
    wraps_above: false,
};

impl Layout for HdfcAccount {
    fn bank(&self) -> StatementBank {
        TABLE.bank
    }

    fn marks(&self) -> &'static [&'static str] {
        &["hdfcbank", "narration", "withdrawal", "deposit"]
    }

    fn read(&self, text: &Text) -> Option<Vec<Statement>> {
        TABLE.read(text)
    }
}
