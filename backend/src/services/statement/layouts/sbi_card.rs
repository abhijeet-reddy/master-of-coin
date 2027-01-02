//! SBI Card: `24 Dec 26 SHOP NAME CITY IN 1,234.00 D`.

use regex::Regex;
use std::sync::LazyLock;

use super::Layout;
use crate::services::statement::{
    Statement, StatementBank, StatementRow, StatementTotals,
    parse::{amount, day, period, re, signed, title},
    text::Text,
};
use crate::types::CurrencyCode;

pub struct SbiCard;

impl Layout for SbiCard {
    fn bank(&self) -> StatementBank {
        StatementBank::SbiCard
    }

    fn marks(&self) -> &'static [&'static str] {
        &["sbicard", "accountsummary"]
    }

    fn read(&self, text: &Text) -> Option<Vec<Statement>> {
        static ROW: LazyLock<Regex> =
            LazyLock::new(|| re(r"^(\d\d \w{3} \d\d) (.+?) ([\d,]+\.\d\d) ([CD])$"));
        static TAX: LazyLock<Regex> =
            LazyLock::new(|| re(r"^[ICSU]+T?GST [A-Z]+ @ ?[\d.]+ ?% ([\d,]+\.\d\d) ([CD])$"));
        static DATE: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)(\d\d \w{3} 20\d\d)$"));
        // Previous balance, credits, purchases, fees and the amount due, on one line.
        static SUMMARY: LazyLock<Regex> = LazyLock::new(|| {
            re(r"(?m)^([\d,.]+)( CR)? ([\d,.]+) ([\d,.]+) ([\d,.]+) ([\d,.]+)( CR)?$")
        });

        let all = text.joined();
        let (from, to) = match period(&all) {
            Some((from, to)) => (Some(from), to),
            None => (None, day(&DATE.captures(&all)?[1])?.date()?),
        };

        let rows = text
            .lines()
            .filter_map(|l| {
                if let Some(c) = ROW.captures(l) {
                    return Some(StatementRow {
                        date: day(&c[1])?.date()?,
                        title: title(&c[2]),
                        amount: signed(&c[3], &c[4] == "C")?,
                        balance: None,
                    });
                }
                // Tax on fees and interest has no date of its own: it is the statement's.
                let c = TAX.captures(l)?;
                Some(StatementRow {
                    date: to,
                    title: "GST on fees and interest".to_string(),
                    amount: signed(&c[1], &c[2] == "C")?,
                    balance: None,
                })
            })
            .collect();

        let totals = all
            .find("ACCOUNT SUMMARY")
            .and_then(|at| SUMMARY.captures(&all[at..]))
            .and_then(|c| {
                let owed = |n: usize| signed(&c[n], c.get(n + 1).is_none());
                Some(StatementTotals {
                    opening: owed(1),
                    credits: amount(&c[3]),
                    debits: Some(amount(&c[4])? + amount(&c[5])?),
                    closing: owed(6),
                })
            })
            .unwrap_or_default();

        Some(vec![Statement {
            bank: self.bank(),
            account: None,
            currency: CurrencyCode::Inr,
            from,
            to,
            rows,
            totals,
        }])
    }
}
