//! IndusInd Bank: `24/12/2026 SHOP NAME CITY IN RETAIL 12 1,234.00 DR`.

use bigdecimal::BigDecimal;
use regex::Regex;
use std::sync::LazyLock;

use super::Layout;
use crate::services::statement::{
    Statement, StatementBank, StatementRow, StatementTotals,
    parse::{AMOUNT, re, signed, slashed, title},
    text::Text,
};
use crate::types::CurrencyCode;

pub struct Indusind;

/// The balance a pattern finds, negative when it is in credit.
fn owed(found: &Regex, text: &str) -> Option<BigDecimal> {
    let c = found.captures(text)?;
    signed(&c[1], &c[2] == "DR")
}

impl Layout for Indusind {
    fn bank(&self) -> StatementBank {
        StatementBank::Indusind
    }

    fn marks(&self) -> &'static [&'static str] {
        &["indusind", "statementdate", "totaloutstanding"]
    }

    fn read(&self, text: &Text) -> Option<Vec<Statement>> {
        static ROW: LazyLock<Regex> = LazyLock::new(|| {
            re(&format!(
                r"^(\d\d/\d\d/\d{{4}}) (.+?) (?:-?\d+ )?({AMOUNT}) (CR|DR)\b"
            ))
        });
        static DATE: LazyLock<Regex> =
            LazyLock::new(|| re(r"Statement Date\n(?:.*\n)??.*?(\d\d/\d\d/\d{4})"));
        // Column headings can stand between the label and the days.
        static FROM: LazyLock<Regex> = LazyLock::new(|| {
            re(r"(?i)Statement Period\b(?:.*\n){0,3}?.*?\b(\d\d/\d\d/\d{4}) to \d\d/\d\d/\d{4}")
        });
        static OPENING: LazyLock<Regex> =
            LazyLock::new(|| re(&format!(r"Previous Balance\n({AMOUNT}) (DR|CR)")));
        static CLOSING: LazyLock<Regex> =
            LazyLock::new(|| re(&format!(r"Total Outstanding\n.*\n({AMOUNT}) (DR|CR)")));

        let all = text.joined();
        let to = slashed(&DATE.captures(&all)?[1])?;
        let rows = text
            .lines()
            .filter_map(|l| {
                let c = ROW.captures(l)?;
                Some(StatementRow {
                    date: slashed(&c[1])?,
                    title: title(&c[2]),
                    amount: signed(&c[3], &c[4] == "CR")?,
                    balance: None,
                })
            })
            .collect();

        Some(vec![Statement {
            bank: self.bank(),
            account: None,
            currency: CurrencyCode::Inr,
            from: FROM
                .captures(&all)
                .and_then(|c| slashed(&c[1]))
                .filter(|from| *from <= to),
            to,
            rows,
            totals: StatementTotals {
                opening: owed(&OPENING, &all),
                closing: owed(&CLOSING, &all),
                ..Default::default()
            },
        }])
    }
}
