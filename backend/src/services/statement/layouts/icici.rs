//! ICICI Bank: `24/12/2026 12345678901 SHOP NAME CITY IN 12 1,234.00`, with `CR` after credits.

use regex::Regex;
use std::sync::LazyLock;

use super::Layout;
use crate::services::statement::{
    Statement, StatementBank, StatementRow, StatementTotals,
    parse::{AMOUNT, DAY, RUPEE, day, period, re, signed, slashed, title},
    text::Text,
};
use crate::types::CurrencyCode;

pub struct Icici;

/// The summary: headings on one line, `= + + -` below them, then the figures in the order of
/// the headings. Older statements give only the amount due.
fn totals(text: &str) -> StatementTotals {
    static HEADINGS: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?i)Total Amount due Previous Balance Purchases ?/ ?Charges Cash .*Payments ?/ ?Credits.*\n",
        )
    });
    static FIGURE: LazyLock<Regex> =
        LazyLock::new(|| re(&format!(r"(?i){RUPEE}({AMOUNT})( ?CR\b)?")));
    static CLOSING: LazyLock<Regex> =
        LazyLock::new(|| re(&format!(r"(?i)Total Amount due\s*{RUPEE}({AMOUNT})( CR)?")));
    /// The signs, the amount due, and the other four.
    const LINES: usize = 4;

    let summary = HEADINGS.find(text).and_then(|h| {
        let below: Vec<&str> = text[h.end()..].lines().take(LINES).collect();
        let below = below.join("\n");
        let mut figures = FIGURE
            .captures_iter(&below)
            .map(|c| signed(&c[1], c.get(2).is_none()));
        let mut next = || figures.next().flatten();
        let (closing, opening, purchases, cash, credits) =
            (next()?, next()?, next()?, next()?, next()?);
        Some(StatementTotals {
            opening: Some(opening),
            credits: Some(credits.abs()),
            debits: Some(purchases + cash),
            closing: Some(closing),
        })
    });
    summary.unwrap_or_else(|| StatementTotals {
        closing: CLOSING
            .captures(text)
            .and_then(|c| signed(&c[1], c.get(2).is_none())),
        ..Default::default()
    })
}

impl Layout for Icici {
    fn bank(&self) -> StatementBank {
        StatementBank::Icici
    }

    fn marks(&self) -> &'static [&'static str] {
        &["icicibank", "statementdate", "totalamountdue"]
    }

    fn read(&self, text: &Text) -> Option<Vec<Statement>> {
        // The serial number tells these rows from any other dated line. The reward points
        // before the amount are left out of the title.
        static ROW: LazyLock<Regex> =
            LazyLock::new(|| re(r"^(\d\d/\d\d/\d{4}) \d+ (.+?) (?:-?\d+ )?([\d,]+\.\d\d)( CR)?$"));
        // Other text can share a line with the heading, and with the date below it.
        static DATE: LazyLock<Regex> = LazyLock::new(|| {
            re(&format!(
                r"(?i)STATEMENT DATE\b(?:\s*:?\s*|[^\n]*\n(?:[^\n]*? )??)({DAY})"
            ))
        });

        let all = text.joined();
        let printed = period(&all);
        // The terms mention "statement date" too, with no date after it.
        let to = DATE
            .captures_iter(&all)
            .find_map(|c| day(&c[1])?.date())
            .or(printed.map(|(_, to)| to))?;
        let rows = text
            .lines()
            .filter_map(|l| {
                let c = ROW.captures(l)?;
                Some(StatementRow {
                    date: slashed(&c[1])?,
                    title: title(&c[2]),
                    amount: signed(&c[3], c.get(4).is_some())?,
                    balance: None,
                })
            })
            .collect();

        Some(vec![Statement {
            bank: self.bank(),
            account: None,
            currency: CurrencyCode::Inr,
            from: printed.map(|(from, _)| from),
            to,
            rows,
            totals: totals(&all),
        }])
    }
}
