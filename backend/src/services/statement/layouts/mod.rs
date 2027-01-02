//! One reader per statement layout, and how a file finds its reader.

use super::{
    Statement, StatementBank, StatementError, StatementKind,
    text::{Text, UNKNOWN},
};

mod account_table;
mod amex_india;
mod axis_account;
mod hdfc;
mod hdfc_account;
mod icici;
mod icici_account;
mod indusind;
mod sbi_card;
mod yes_bank;

/// Reads the statements of one bank.
trait Layout: Sync {
    fn bank(&self) -> StatementBank;

    /// Words that every statement with this layout has, in lower case without spaces.
    fn marks(&self) -> &'static [&'static str];

    /// One statement per account in the file. `None` when the parts the reader can't do
    /// without are missing.
    fn read(&self, text: &Text) -> Option<Vec<Statement>>;
}

const LAYOUTS: [&dyn Layout; 9] = [
    &amex_india::AmexIndia,
    &axis_account::AxisAccount,
    &hdfc::Hdfc,
    &hdfc_account::HdfcAccount,
    &icici::Icici,
    &icici_account::IciciAccount,
    &indusind::Indusind,
    &sbi_card::SbiCard,
    &yes_bank::YesBank,
];

fn has_rows(statements: &[Statement]) -> bool {
    statements.iter().any(|s| !s.rows.is_empty())
}

/// Read the text with the chosen bank's reader, or with the one that recognises it.
pub fn read(text: &Text, bank: Option<StatementBank>) -> Result<Vec<Statement>, StatementError> {
    if let Some(bank) = bank {
        let statements = LAYOUTS
            .iter()
            .find(|l| l.bank() == bank)
            .and_then(|l| l.read(text));
        return match statements {
            // An account can have a month without transactions, and its reader makes sure.
            Some(s) if bank.kind() == StatementKind::Account || has_rows(&s) => Ok(s),
            _ => Err(StatementError::NotThisBank { bank }),
        };
    }

    // Without spaces, because a heading's letters may be spaced apart. Some fonts have no
    // character for a tab.
    let plain: String = text
        .lines()
        .flat_map(str::chars)
        .filter(|c| !c.is_whitespace() && *c != UNKNOWN)
        .flat_map(char::to_lowercase)
        .collect();
    let marked: Vec<_> = LAYOUTS
        .iter()
        .filter(|l| l.marks().iter().all(|m| plain.contains(m)))
        .collect();
    let mut read: Vec<Vec<Statement>> = marked.iter().filter_map(|l| l.read(text)).collect();
    // Another bank's name can turn up in a payment's description. Its reader finds no rows, or
    // for an account can't read it.
    if marked.len() > 1 {
        read.retain(|s| has_rows(s) || s.iter().all(|s| s.bank.kind() == StatementKind::Account));
    }
    match (read.len(), marked.as_slice()) {
        (1, _) => Ok(read.remove(0)),
        (0, [only]) => Err(StatementError::NewLayout { bank: only.bank() }),
        // Two readers that both find rows would be a guess.
        _ => Err(StatementError::NotRecognised),
    }
}
