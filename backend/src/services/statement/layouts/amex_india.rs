//! American Express India: `December06 SHOP NAME CITY 1,234.00`, with `CR` on the line below
//! credits.
//!
//! Rows have no year, so it comes from the statement period, which can cross New Year. The
//! pages of terms have worked examples that look like rows and must not become any.

use chrono::{Duration, NaiveDate};
use regex::Regex;
use std::sync::LazyLock;

use super::Layout;
use crate::services::statement::{
    Statement, StatementBank, StatementRow, StatementTotals,
    parse::{AMOUNT, DAY, day, period, re, signed, title},
    text::{Line, Text},
};
use crate::types::CurrencyCode;

pub struct AmexIndia;

/// A purchase can reach the statement this long before the period starts.
const LATE_DAYS: i64 = 90;
/// `CR` is on one of the lines right below the amount.
const LINES_TO_CR: usize = 3;

static ROW: LazyLock<Regex> = LazyLock::new(|| {
    const MONTH: &str =
        "(?:January|February|March|April|May|June|July|August|September|October|November|December)";
    re(&format!(
        r"^({MONTH} ?\d{{1,2}}) (?:{MONTH} ?\d{{1,2}} )?(.+?) ({AMOUNT})( ?CR)?$"
    ))
});
static TERMS: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)illustrat|for example|most important terms|interest[- ]free (?:credit )?period")
});

impl Layout for AmexIndia {
    fn bank(&self) -> StatementBank {
        StatementBank::AmexIndia
    }

    fn marks(&self) -> &'static [&'static str] {
        &["americanexpress", "openingbalance", "closingbalance"]
    }

    fn read(&self, text: &Text) -> Option<Vec<Statement>> {
        static DATE: LazyLock<Regex> =
            LazyLock::new(|| re(&format!(r"(?i)Statement Date\s*:?\s*({DAY})")));

        let all = text.joined();
        let (from, to) = match period(&all) {
            Some((from, to)) => (Some(from), to),
            None => (None, day(&DATE.captures(&all)?[1])?.date()?),
        };
        let earliest = from.unwrap_or(to) - Duration::days(LATE_DAYS);
        let rows = text
            .pages
            .iter()
            .enumerate()
            // The first page has the summary, whatever else is printed on it.
            .filter(|(n, page)| *n == 0 || !page.iter().any(|l| TERMS.is_match(&l.text)))
            .flat_map(|(_, page)| rows(page, earliest, to))
            .collect();

        Some(vec![Statement {
            bank: self.bank(),
            account: None,
            currency: CurrencyCode::Inr,
            from,
            to,
            rows,
            totals: totals(&all).unwrap_or_default(),
        }])
    }
}

fn rows(page: &[Line], earliest: NaiveDate, to: NaiveDate) -> Vec<StatementRow> {
    static CREDIT: LazyLock<Regex> = LazyLock::new(|| re(r"(?:^| )CR$"));

    page.iter()
        .enumerate()
        .filter_map(|(i, l)| {
            let c = ROW.captures(&l.text)?;
            let date = day(&c[1])?.on_or_before(to).filter(|d| *d >= earliest)?;
            let credit = c.get(4).is_some()
                || page[i + 1..]
                    .iter()
                    .take(LINES_TO_CR)
                    .take_while(|l| !ROW.is_match(&l.text))
                    .any(|l| CREDIT.is_match(&l.text));
            Some(StatementRow {
                date,
                title: title(&c[2]),
                amount: signed(&c[3], credit)?,
                balance: None,
            })
        })
        .collect()
}

/// The four figures after `Opening Balance`, `New Credits`, `New Debits`, `Closing Balance`.
fn totals(text: &str) -> Option<StatementTotals> {
    static FIGURE: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"({AMOUNT})( ?CR)?")));

    let summary = &text[text.find("Opening Balance")?..];
    let mut figures = FIGURE
        .captures_iter(summary)
        .map(|c| signed(&c[1], c.get(2).is_none()));
    let mut next = || figures.next().flatten();
    let (opening, credits, debits, closing) = (next()?, next()?, next()?, next()?);
    Some(StatementTotals {
        opening: Some(opening),
        credits: Some(credits.abs()),
        debits: Some(debits.abs()),
        closing: Some(closing),
    })
}
