//! One reader per statement layout, and how a file finds its reader.

use super::{Statement, StatementBank, StatementError, text::Text};

mod amex_india;
mod hdfc;
mod icici;
mod indusind;
mod sbi_card;
mod yes_bank;

/// Reads the statements of one bank.
trait Layout: Sync {
    fn bank(&self) -> StatementBank;

    /// Words that every statement with this layout has, in lower case without spaces.
    fn marks(&self) -> &'static [&'static str];

    /// `None` when the parts the reader can't do without are missing.
    fn read(&self, text: &Text) -> Option<Statement>;
}

const LAYOUTS: [&dyn Layout; 6] = [
    &amex_india::AmexIndia,
    &hdfc::Hdfc,
    &icici::Icici,
    &indusind::Indusind,
    &sbi_card::SbiCard,
    &yes_bank::YesBank,
];

/// Read the text with the chosen bank's reader, or with the one that recognises it.
pub fn read(text: &Text, bank: Option<StatementBank>) -> Result<Statement, StatementError> {
    if let Some(bank) = bank {
        let statement = LAYOUTS
            .iter()
            .find(|l| l.bank() == bank)
            .and_then(|l| l.read(text));
        return match statement {
            Some(s) if !s.rows.is_empty() => Ok(s),
            _ => Err(StatementError::NotThisBank { bank }),
        };
    }

    // Without spaces, because a heading's letters may be spaced apart.
    let plain: String = text
        .lines()
        .flat_map(str::chars)
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    let marked: Vec<_> = LAYOUTS
        .iter()
        .filter(|l| l.marks().iter().all(|m| plain.contains(m)))
        .collect();
    let mut read: Vec<Statement> = marked.iter().filter_map(|l| l.read(text)).collect();
    // Another bank's name can turn up in a payment's description. Its reader finds no rows.
    if read.len() > 1 {
        read.retain(|s| !s.rows.is_empty());
    }
    match (read.len(), marked.as_slice()) {
        (1, _) => Ok(read.remove(0)),
        (0, [only]) => Err(StatementError::NewLayout { bank: only.bank() }),
        // Two readers that both find rows would be a guess.
        _ => Err(StatementError::NotRecognised),
    }
}
