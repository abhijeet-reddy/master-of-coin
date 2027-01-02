//! The table of a bank account statement, where every row prints the balance after it (#446).
//!
//! The banks differ in their headings, in how a date looks, and in which amount column comes
//! first. [`Table`] holds those, and the rest is the same for all of them:
//!
//! - A row starts with a date and ends with an amount and a balance. Other dated lines, such as
//!   a value date inside a description, are not rows.
//! - Whether money came in or went out is what the balance did. The columns only say it where
//!   the balance doesn't.
//! - A total ends the table. Some banks print one on every page, so the same account can go
//!   on in a next table, without a balance before it. Anything else is another account.

use bigdecimal::BigDecimal;
use chrono::NaiveDate;
use regex::Regex;
use std::str::FromStr;
use std::sync::LazyLock;

use crate::services::statement::{
    Statement, StatementBank, StatementRow, StatementTotals,
    parse::{DAY, day, period, re, title},
    text::{Line, Text, UNKNOWN},
};
use crate::types::CurrencyCode;

/// What is special about one bank's table.
pub struct Table {
    pub bank: StatementBank,
    /// Words of the heading, in lower case without spaces.
    pub heading: &'static [&'static str],
    /// What divides day, month and year.
    pub date_mark: char,
    pub deposits_first: bool,
    pub wraps: Wraps,
}

/// Where the lines of a long description stand.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wraps {
    /// Below the line with the date.
    Below,
    /// Above and below it.
    Around,
    /// Above and below it, as far up as down.
    Centred,
}

/// A heading can take up this many lines.
const HEADING_LINES: usize = 3;
/// Lines further apart than this many times their size don't belong to one description.
const LEADING: f64 = 1.75;
/// The space between two rows is at least this much more than between lines of one.
const ROW_GAP: f64 = 1.15;

/// An amount column of a row: the figure, or a dash where it is empty.
type Figure = Option<BigDecimal>;

/// A line taken apart.
struct Parts {
    date: Option<NaiveDate>,
    words: String,
    /// The figures it ends with, at most three.
    figures: Vec<Figure>,
}

enum Kind {
    /// The balance before the first row, or carried over to another page.
    Opening(BigDecimal),
    Row(NaiveDate),
    Closing(BigDecimal),
    Total,
    Words,
}

/// The line with a row's date, and where its description starts.
struct RowLine<'a> {
    line: &'a Line,
    top: f64,
}

/// An account while its table is read.
#[derive(Default)]
struct Account {
    number: Option<String>,
    opening: Option<BigDecimal>,
    rows: Vec<StatementRow>,
    balance: Option<BigDecimal>,
    closing: Option<BigDecimal>,
    /// Deposits and withdrawals, as printed below the rows. With a total on every page, all
    /// of them together.
    total: Option<(BigDecimal, BigDecimal)>,
}

/// Lower case, without spaces. A heading's letters may be spaced apart.
fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `1,234.00`, `-1,234.00`, `₹1,234.00` or `1,234.00Cr`. Overdrawn is negative.
fn figure(word: &str) -> Option<BigDecimal> {
    static FIGURE: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?i)^(?:₹|`|Rs\.?|INR)?(-?)([\d,]*\.\d\d)\(?(cr|dr)?\)?$"));
    let c = FIGURE.captures(word)?;
    let amount = BigDecimal::from_str(&c[2].replace(',', "")).ok()?;
    let owed = c
        .get(3)
        .is_some_and(|m| m.as_str().eq_ignore_ascii_case("dr"));
    Some(if owed || !c[1].is_empty() {
        -amount
    } else {
        amount
    })
}

impl Table {
    /// Every account in the text, or `None` when a part of one can't be read.
    pub fn read(&self, text: &Text) -> Option<Vec<Statement>> {
        // A tab between words has no character of its own in some fonts.
        let mut text = text.clone();
        for line in text.pages.iter_mut().flatten() {
            line.text = line.text.replace(UNKNOWN, " ");
        }
        let (accounts, from, to) = self.accounts(&text)?;
        accounts
            .into_iter()
            .map(|a| self.statement(a, from, to))
            .collect()
    }

    fn accounts(&self, text: &Text) -> Option<(Vec<Account>, Option<NaiveDate>, NaiveDate)> {
        // `Savings Account 000000001234`, `A/c No: XXXXXXXX1234`
        static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
            re(r"(?i)\b(?:account|a/c)\b[^\d\n]{0,40}?[\dx*]{4,}?(\d{2,4})(?:[^\d]|$)")
        });
        static ABOUT: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bstatement\b.*\baccount\b"));

        let mut accounts: Vec<Account> = Vec::new();
        let mut number: Option<String> = None;
        // Taken from a line that says whose statement this is, not from a mention of an account.
        let mut number_is_sure = false;
        let mut opening: Option<BigDecimal> = None;
        let mut in_table = false;
        let mut above_table: Vec<&str> = Vec::new();
        let mut seen_table = false;

        for page in &text.pages {
            let mut recent: Vec<String> = Vec::new();
            // Lines that may belong to the row above or below them.
            let mut waiting: Vec<&Line> = Vec::new();
            let mut row_above: Option<RowLine> = None;

            for line in page {
                let about = ABOUT.is_match(&line.text);
                if (about || !(in_table || number_is_sure))
                    && let Some(c) = NUMBER.captures(&line.text)
                {
                    number = Some(c[1].to_string());
                    number_is_sure = about;
                }
                if !seen_table {
                    above_table.push(&line.text);
                }

                recent.push(squash(&line.text));
                let heading = (1..=HEADING_LINES.min(recent.len())).any(|n| {
                    let lines = recent[recent.len() - n..].concat();
                    self.heading.iter().all(|w| lines.contains(w))
                });
                if heading {
                    recent.clear();
                    end_of_row(accounts.last_mut(), row_above.take(), &mut waiting);
                    (in_table, seen_table) = (true, true);
                    continue;
                }

                let parts = self.parts(line);
                let kind = parts.kind();
                if let Kind::Opening(balance) = kind {
                    end_of_row(accounts.last_mut(), row_above.take(), &mut waiting);
                    // Pages can repeat where the account opened, or where the last page ended.
                    let repeated = accounts.last().is_some_and(|a| {
                        a.total.is_none()
                            && a.number == number
                            && [&a.opening, &a.balance].contains(&&Some(balance.clone()))
                    });
                    opening = (!repeated).then_some(balance);
                    continue;
                }
                if !in_table {
                    continue;
                }
                if matches!(kind, Kind::Words) {
                    waiting.push(line);
                    continue;
                }

                let same = accounts.last().is_some_and(|a| {
                    let goes_on = a.total.is_none() || number.is_some();
                    opening.is_none() && goes_on && a.number == number
                });
                if !same {
                    row_above = None;
                    accounts.push(Account {
                        number: number.clone(),
                        balance: opening.clone(),
                        opening: opening.take(),
                        ..Default::default()
                    });
                }
                let account = accounts.last_mut()?;
                match kind {
                    Kind::Row(date) => {
                        let above = self.share(account, row_above, line, &mut waiting);
                        self.add(account, date, &words_of(&above), &parts)?;
                        let top = above.first().map_or(line.baseline, |l| l.baseline);
                        row_above = Some(RowLine { line, top });
                    }
                    Kind::Closing(balance) => {
                        end_of_row(Some(account), row_above.take(), &mut waiting);
                        account.closing = Some(balance);
                    }
                    Kind::Total => {
                        end_of_row(Some(account), row_above.take(), &mut waiting);
                        let (first, second) = (parts.at(0), parts.at(1));
                        let (came_in, went_out) = if self.deposits_first {
                            (first, second)
                        } else {
                            (second, first)
                        };
                        let (pages_in, pages_out) = account.total.take().unwrap_or_default();
                        account.total = Some((pages_in + came_in, pages_out + went_out));
                        (in_table, number_is_sure) = (false, false);
                    }
                    Kind::Opening(_) | Kind::Words => {}
                }
            }
            end_of_row(accounts.last_mut(), row_above, &mut waiting);
        }

        let (from, to) = match period(&text.joined()) {
            Some((from, to)) => (Some(from), to),
            None => {
                let last = accounts.iter().flat_map(|a| &a.rows).map(|r| r.date).max();
                (None, last.or_else(|| last_day(&above_table))?)
            }
        };
        (!accounts.is_empty()).then_some((accounts, from, to))
    }

    /// The date a line starts with, and what follows. There isn't always a space between them.
    fn dated<'a>(&self, line: &'a str) -> Option<(NaiveDate, &'a str)> {
        const DATE: usize = "24-12-2026".len();
        let (date, rest) = line.split_at_checked(DATE)?;
        let format = format!("%d{0}%m{0}%Y", self.date_mark);
        Some((NaiveDate::parse_from_str(date, &format).ok()?, rest))
    }

    fn parts(&self, line: &Line) -> Parts {
        let (date, rest) = match self.dated(&line.text) {
            Some((date, rest)) => (Some(date), rest),
            None => (None, line.text.as_str()),
        };
        let all: Vec<&str> = rest.split_whitespace().collect();
        let mut words = all.clone();

        let mut figures = Vec::new();
        while figures.len() < 3 {
            let found = match words.as_slice() {
                [.., amount, side]
                    if ["cr", "dr", "(cr)", "(dr)"].contains(&side.to_lowercase().as_str()) =>
                {
                    figure(&format!("{amount}{side}")).map(|f| (Some(f), 2))
                }
                [.., "-" | "--"] if !figures.is_empty() => Some((None, 1)),
                [.., amount] => figure(amount).map(|f| (Some(f), 1)),
                [] => None,
            };
            let Some((found, used)) = found else { break };
            figures.insert(0, found);
            words.truncate(words.len() - used);
        }
        // Three figures are a row with both columns, and one of those is empty. Otherwise the
        // first is the end of the description.
        let zero = BigDecimal::from(0);
        let empty = |f: &Figure| f.as_ref().is_none_or(|f| *f == zero);
        if let [first, second, _] = figures.as_slice()
            && date.is_some()
            && !empty(first)
            && !empty(second)
        {
            words = all[..=words.len()].to_vec();
            figures.remove(0);
        }
        Parts {
            date,
            words: words.join(" "),
            figures,
        }
    }

    /// The part of a description above `line`. What belongs to the row before goes there.
    fn share<'a>(
        &self,
        account: &mut Account,
        row_above: Option<RowLine>,
        line: &'a Line,
        waiting: &mut Vec<&'a Line>,
    ) -> Vec<&'a Line> {
        let Some(before) = row_above else {
            let near = waiting
                .iter()
                .rev()
                .scan(line, |below, l| {
                    let near = close(l, below);
                    *below = l;
                    near.then_some(())
                })
                .count();
            let own = waiting.split_off(waiting.len() - near);
            waiting.clear();
            return if self.wraps == Wraps::Below {
                Vec::new()
            } else {
                own
            };
        };
        // The widest gap is the one between the two rows.
        let gaps: Vec<f64> = std::iter::once(before.line)
            .chain(waiting.iter().copied())
            .zip(waiting.iter().copied().chain([line]))
            .map(|(a, b)| b.baseline - a.baseline)
            .collect();
        let widest = gaps.iter().copied().fold(0.0, f64::max);
        let narrowest = gaps.iter().copied().fold(f64::INFINITY, f64::min);
        let below = match self.wraps {
            Wraps::Below => None,
            Wraps::Around => gaps
                .iter()
                .position(|g| *g == widest)
                .filter(|_| widest > narrowest * ROW_GAP),
            // Several can be about as wide. Then the row before ends as far below its date as
            // it starts above it.
            Wraps::Centred => {
                let middle = before.line.baseline;
                let uneven = |lines: usize| {
                    let end = lines.checked_sub(1).map_or(middle, |i| waiting[i].baseline);
                    ((end - middle) - (middle - before.top)).abs()
                };
                (0..gaps.len())
                    .filter(|i| gaps[*i] * ROW_GAP >= widest)
                    .min_by(|a, b| uneven(*a).total_cmp(&uneven(*b)))
            }
        };
        let own = waiting.split_off(below.unwrap_or(waiting.len()));
        extend_title(account, waiting);
        waiting.clear();
        own
    }

    fn add(
        &self,
        account: &mut Account,
        date: NaiveDate,
        above: &str,
        parts: &Parts,
    ) -> Option<()> {
        let zero = BigDecimal::from(0);
        let balance = parts.figures.last()?.clone()?;
        // By column, where both are printed.
        let (amount, column) = match parts.figures.as_slice() {
            [first, second, _] => {
                let (first, second) = (first.clone(), second.clone());
                let in_first = first.as_ref().is_some_and(|f| *f != zero);
                let amount = if in_first { first } else { second }?;
                (amount.abs(), Some(in_first == self.deposits_first))
            }
            [only, _] => (only.clone()?.abs(), None),
            _ => return None,
        };
        // Without a balance before it, only the column says which way the money went.
        let before = account.balance.take();
        let came_in = match &before {
            Some(before) => {
                let change = &balance - before;
                if change == amount {
                    true
                } else if change == -&amount {
                    false
                } else {
                    // The check on the balances points this row out.
                    column.unwrap_or(change > zero)
                }
            }
            None => column?,
        };
        let amount = if came_in { amount } else { -amount };
        if before.is_none() {
            account.opening = Some(&balance - &amount);
        }
        account.balance = Some(balance.clone());
        // One printed above this row was that of a page.
        account.closing = None;
        account.rows.push(StatementRow {
            date,
            title: title(&format!("{above} {}", parts.words)),
            amount,
            balance: Some(balance),
        });
        Some(())
    }

    fn statement(
        &self,
        mut account: Account,
        from: Option<NaiveDate>,
        to: NaiveDate,
    ) -> Option<Statement> {
        static VALUE_DATE: LazyLock<Regex> =
            LazyLock::new(|| re(r"(?i)\(?\bvalue (?:dt|date)\b\s*:?\s*\d\d[/-]\d\d[/-]\d{4}\)?"));
        for row in &mut account.rows {
            row.title = title(&VALUE_DATE.replace_all(&row.title, " "));
        }
        let (credits, debits) = account
            .total
            .map_or((None, None), |(i, o)| (Some(i), Some(o)));
        // No rows is only right when the statement says that nothing happened. Otherwise they
        // are there, in a form this reader doesn't know.
        if account.rows.is_empty() {
            let zero = Some(BigDecimal::from(0));
            let still = account.closing.is_some() && account.closing == account.opening;
            let nothing = credits == zero && debits == zero;
            if account.opening.is_none() || !(still || nothing) {
                return None;
            }
        }
        Some(Statement {
            bank: self.bank,
            account: account.number,
            currency: CurrencyCode::Inr,
            from,
            to,
            rows: account.rows,
            totals: StatementTotals {
                opening: account.opening,
                credits,
                debits,
                // The balance after the last row is the closing balance.
                closing: account.closing.or(account.balance),
            },
        })
    }
}

impl Parts {
    fn at(&self, column: usize) -> BigDecimal {
        self.figures
            .get(column)
            .cloned()
            .flatten()
            .unwrap_or_default()
            .abs()
    }

    fn kind(&self) -> Kind {
        static OPENING: LazyLock<Regex> = LazyLock::new(|| {
            re(r"^(?:openingbalance|(?:balance)?(?:bf|broughtforward))(?:ason\d+)?(?:inr|rs)?$")
        });
        static CLOSING: LazyLock<Regex> =
            LazyLock::new(|| re(r"^closingbalance(?:ason\d+)?(?:inr|rs)?$"));

        let Some(last) = self.figures.last().cloned().flatten() else {
            return Kind::Words;
        };
        let plain: String = squash(&self.words)
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect();
        if OPENING.is_match(&plain) {
            Kind::Opening(last)
        } else if CLOSING.is_match(&plain) {
            Kind::Closing(last)
        } else if self.figures.iter().flatten().count() < 2 {
            Kind::Words
        } else if let Some(date) = self.date {
            Kind::Row(date)
        } else if plain.starts_with("total") {
            Kind::Total
        } else {
            Kind::Words
        }
    }
}

/// Whether two lines are as near each other as lines of one description.
fn close(above: &Line, below: &Line) -> bool {
    below.baseline - above.baseline <= LEADING * above.size.max(below.size)
}

fn words_of(lines: &[&Line]) -> String {
    let words: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    words.join(" ")
}

fn extend_title(account: &mut Account, lines: &[&Line]) {
    if let Some(row) = account.rows.last_mut() {
        row.title = title(&format!("{} {}", row.title, words_of(lines)));
    }
}

/// Nothing but the end of the row's own description can still follow it. What stands further
/// off is the foot of the page.
fn end_of_row(account: Option<&mut Account>, row: Option<RowLine>, waiting: &mut Vec<&Line>) {
    if let (Some(account), Some(row)) = (account, row) {
        let own = waiting
            .iter()
            .scan(row.line, |above, l| {
                let near = close(above, l);
                *above = l;
                near.then_some(())
            })
            .count();
        extend_title(account, &waiting[..own]);
    }
    waiting.clear();
}

/// The latest day named in these lines.
fn last_day(lines: &[&str]) -> Option<NaiveDate> {
    static ANY: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"\b{DAY}")));
    lines
        .iter()
        .flat_map(|l| ANY.find_iter(l))
        .filter_map(|d| day(d.as_str())?.date())
        .max()
}
