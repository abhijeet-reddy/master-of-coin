//! Yes Bank: `24/12/2026 SHOP NAME - Ref No: 123 Category 1,234.00 Dr`.

use bigdecimal::BigDecimal;
use regex::Regex;
use std::sync::LazyLock;

use super::Layout;
use crate::services::statement::{
    Statement, StatementBank, StatementRow, StatementTotals,
    parse::{AMOUNT, DAY, amount, day, period, re, signed, slashed, title},
    text::Text,
};
use crate::types::CurrencyCode;

pub struct YesBank;

/// The figure a pattern finds, negative when it is in credit.
fn owed(found: &Regex, text: &str) -> Option<BigDecimal> {
    let c = found.captures(text)?;
    signed(&c[1], c.get(2).is_none_or(|m| m.as_str() == "Dr"))
}

/// The balance printed for a label, looked for only up to the next label.
///
/// A balance ends in `Dr` or `Cr`, which a limit printed beside it does not. Only a zero has
/// neither, so without a marked figure a zero there is the balance.
fn field(label: &str, next: &[&str], text: &str) -> Option<BigDecimal> {
    static FIGURE: LazyLock<Regex> =
        LazyLock::new(|| re(&format!(r"Rs\. ?({AMOUNT})(?: (Dr|Cr)\b)?")));

    let after = &text[text.find(label)? + label.len()..];
    let end = next.iter().filter_map(|n| after.find(n)).min();
    let own = &after[..end.unwrap_or(after.len())];
    let marked = FIGURE.captures_iter(own).find(|c| c.get(2).is_some());
    if let Some(c) = marked {
        return signed(&c[1], &c[2] == "Dr");
    }
    let zero = BigDecimal::from(0);
    FIGURE
        .captures_iter(own)
        .filter_map(|c| amount(&c[1]))
        .find(|a| *a == zero)
}

impl Layout for YesBank {
    fn bank(&self) -> StatementBank {
        StatementBank::YesBank
    }

    fn marks(&self) -> &'static [&'static str] {
        &["yesbank", "statementdetails", "previousbalance"]
    }

    fn read(&self, text: &Text) -> Option<Vec<Statement>> {
        // A description that wraps can leave only the date and the amount on this line.
        static ROW: LazyLock<Regex> =
            LazyLock::new(|| re(r"^(\d\d/\d\d/\d{4})(?: (.+?))? ([\d,]+\.\d\d) (Dr|Cr)$"));
        static DATE: LazyLock<Regex> =
            LazyLock::new(|| re(&format!(r"Statement Date\s*:\s*({DAY})")));
        const OPENING: &str = "Previous Balance";
        const DEBITS: &str = "Current Purchases";
        const CREDITS: &str = "Payment & Credits Received";
        static CLOSING: LazyLock<Regex> = LazyLock::new(|| {
            re(&format!(
                r"(?s)Total Amount Due\s*:.*?\nRs\. ?({AMOUNT})(?: (Dr|Cr))?"
            ))
        });

        let all = text.joined();
        let printed = period(&all);
        let to = DATE
            .captures(&all)
            .and_then(|c| day(&c[1])?.date())
            .or(printed.map(|(_, to)| to))?;

        let body: Vec<&str> = text
            .lines()
            .skip_while(|l| !l.contains("Statement Details"))
            .collect();
        let rows = body
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                let c = ROW.captures(l)?;
                // A long description starts on the line above, up to "Ref No:".
                let own = c.get(2).map_or("", |m| m.as_str());
                let above = i.checked_sub(1).map(|n| body[n]);
                let whole = match above
                    .filter(|a| a.ends_with("Ref No:") || (own.is_empty() && !ROW.is_match(a)))
                {
                    Some(above) => format!("{above} {own}"),
                    None => own.to_string(),
                };
                Some(StatementRow {
                    date: slashed(&c[1])?,
                    title: title(whole.split(" - Ref No").next().unwrap_or_default()),
                    amount: signed(&c[3], &c[4] == "Cr")?,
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
            totals: StatementTotals {
                opening: field(OPENING, &[DEBITS, CREDITS], &all),
                credits: field(CREDITS, &["Total Amount Due"], &all).map(|a| a.abs()),
                debits: field(DEBITS, &[CREDITS], &all),
                closing: owed(&CLOSING, &all),
            },
        }])
    }
}
