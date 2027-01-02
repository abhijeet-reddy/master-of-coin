//! HDFC Bank: `24/12/2026| 14:05 SHOP NAME + 12 C 1,234.00`, with a `+` right before the
//! amount of a credit.
//!
//! The rupee sign is a letter in the bank's own font, and comes out as `C`.

use regex::Regex;
use std::sync::LazyLock;

use super::Layout;
use crate::services::statement::{
    Statement, StatementBank, StatementRow, StatementTotals,
    parse::{DAY, RUPEE, amount, day, period, re, signed, slashed, title},
    text::Text,
};
use crate::types::CurrencyCode;

pub struct Hdfc;

/// Whether the text says something, and isn't only reward points and signs.
fn has_words(s: &str) -> bool {
    static WORD: LazyLock<Regex> = LazyLock::new(|| re(r"[A-Za-z]{3}"));
    WORD.is_match(s)
}

impl Layout for Hdfc {
    fn bank(&self) -> StatementBank {
        StatementBank::Hdfc
    }

    fn marks(&self) -> &'static [&'static str] {
        &["hdfcbank", "statementdate", "date&time"]
    }

    fn read(&self, text: &Text) -> Option<Vec<Statement>> {
        static ROW: LazyLock<Regex> = LazyLock::new(|| {
            re(&format!(
                r"^(\d\d/\d\d/\d{{4}}) ?\| ?\d\d:\d\d (.*?)(\+ ?)?{RUPEE}([\d,]+\.\d\d)"
            ))
        });
        static DATE: LazyLock<Regex> =
            LazyLock::new(|| re(&format!(r"Statement Date\s*:?\s*({DAY})")));
        // Previous balance - credits + purchases + charges = amount due. The amount due itself
        // is set in large type, so where it lands among the lines differs. The sum gives it.
        static SUMMARY: LazyLock<Regex> = LazyLock::new(|| {
            let n = format!(r"{RUPEE}(-?[\d,]+(?:\.\d+)?)");
            re(&format!(r"{n}\s*[-–]?\s*{n}\s*\+\s*{n}\s*\+\s*{n}\s*="))
        });

        let all = text.joined();
        let to = day(&DATE.captures(&all)?[1])?.date()?;
        let body: Vec<&str> = text
            .lines()
            .skip_while(|l| !l.contains("DATE & TIME"))
            .collect();
        let rows = body
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                let c = ROW.captures(l)?;
                let own = c[2].trim_matches(|x: char| " +-".contains(x) || x.is_ascii_digit());
                // A long description is printed on the line above its row.
                let above = i
                    .checked_sub(1)
                    .map(|n| body[n])
                    .filter(|_| !has_words(own));
                Some(StatementRow {
                    date: slashed(&c[1])?,
                    title: title(above.unwrap_or(own)),
                    amount: signed(&c[4], c.get(3).is_some())?,
                    balance: None,
                })
            })
            .collect();

        let totals = SUMMARY
            .captures(&all)
            .and_then(|c| {
                let (opening, credits) = (amount(&c[1])?, amount(&c[2])?);
                let debits = amount(&c[3])? + amount(&c[4])?;
                Some(StatementTotals {
                    closing: Some(&opening - &credits + &debits),
                    opening: Some(opening),
                    credits: Some(credits),
                    debits: Some(debits),
                })
            })
            .unwrap_or_default();

        Some(vec![Statement {
            bank: self.bank(),
            account: None,
            currency: CurrencyCode::Inr,
            from: period(&all).map(|(from, _)| from),
            to,
            rows,
            totals,
        }])
    }
}
