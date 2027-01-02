//! Dates and amounts as Indian statements print them.

use bigdecimal::BigDecimal;
use chrono::{Datelike, NaiveDate};
use regex::Regex;
use std::str::FromStr;
use std::sync::LazyLock;

/// A printed amount: `1,23,456.00`, `950.00` or `.50`.
pub const AMOUNT: &str = r"[\d,]*\.\d\d";
/// The rupee sign, or what a bank's own font leaves of it.
pub const RUPEE: &str = r"(?:[₹`C\x{FFFD}]|Rs\.?|INR)?\s*";
/// `December06`, `December 6, 2026`, `24 Dec 26`, `24 Dec, 2026`, `24/12/2026` or `24-12-2026`.
pub const DAY: &str = r"(?:\d\d[/-]\d\d[/-]\d{4}|[A-Za-z]{3,9}\s*\d{1,2}(?:\s*,?\s*\d{4})?|\d{1,2}\s*[A-Za-z]{3,9}(?:\s*,?\s*(?:\d{4}|\d\d\b))?)";
/// The longest title the database takes.
const MAX_TITLE: usize = 255;

/// A pattern written in the source, so it can't fail on anyone's file.
pub fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a fixed pattern compiles")
}

/// `1,23,456.00` as a number. Commas are only grouping.
pub fn amount(s: &str) -> Option<BigDecimal> {
    BigDecimal::from_str(&s.replace([',', ' '], "")).ok()
}

/// The amount as it is, or turned round.
pub fn signed(s: &str, positive: bool) -> Option<BigDecimal> {
    amount(s).map(|a| if positive { a } else { -a })
}

pub fn title(s: &str) -> String {
    let words = s.split_whitespace().collect::<Vec<_>>().join(" ");
    words.chars().take(MAX_TITLE).collect()
}

/// `24/12/2026`
pub fn slashed(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%d/%m/%Y").ok()
}

/// A day and month, with the year where it is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Day {
    pub day: u32,
    pub month: u32,
    pub year: Option<i32>,
}

impl Day {
    pub fn date(self) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(self.year?, self.month, self.day)
    }

    /// The last time this day came round on or before `end`. Four years cover 29 February.
    pub fn on_or_before(self, end: NaiveDate) -> Option<NaiveDate> {
        (0..=4)
            .filter_map(|back| NaiveDate::from_ymd_opt(end.year() - back, self.month, self.day))
            .find(|d| *d <= end)
    }
}

/// Any of the forms in [`DAY`].
pub fn day(s: &str) -> Option<Day> {
    static MONTH_FIRST: LazyLock<Regex> =
        LazyLock::new(|| re(r"^([A-Za-z]{3,9})\s*(\d{1,2})(?:\s*,?\s*(\d{4}))?$"));
    static DAY_FIRST: LazyLock<Regex> =
        LazyLock::new(|| re(r"^(\d{1,2})\s*([A-Za-z]{3,9})(?:\s*,?\s*(\d{4}|\d\d))?$"));

    let s = s.trim();
    if let Some(date) = slashed(&s.replace('-', "/")) {
        return Some(Day {
            day: date.day(),
            month: date.month(),
            year: Some(date.year()),
        });
    }
    let (found, name, number) = match MONTH_FIRST.captures(s) {
        Some(c) => (c, 1, 2),
        None => (DAY_FIRST.captures(s)?, 2, 1),
    };
    let year = match found.get(3) {
        Some(y) => {
            let n: i32 = y.as_str().parse().ok()?;
            Some(if n < 100 { n + 2000 } else { n })
        }
        None => None,
    };
    Some(Day {
        day: found[number].parse().ok()?,
        month: month(&found[name])?,
        year,
    })
}

/// A month by its English name or the start of it (`Dec`, `Sept`).
fn month(name: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let name = name.to_lowercase();
    let found = MONTHS.iter().position(|m| m.starts_with(&name))?;
    u32::try_from(found + 1).ok()
}

/// The statement period, from `From <day> to <day>` or `Statement Period: <day> to <day>`.
/// The first day may leave out its year. Where other labels share the line, the days are on
/// the line below.
pub fn period(text: &str) -> Option<(NaiveDate, NaiveDate)> {
    static PERIOD: LazyLock<Regex> = LazyLock::new(|| {
        re(&format!(
            r"(?i)(?:from|period)\s*:?\s*(?:(?:of|from)\s*:?\s*)?({DAY})\s*(?:to|-)\s*:?\s*({DAY})"
        ))
    });
    static BELOW: LazyLock<Regex> = LazyLock::new(|| {
        re(&format!(
            r"(?i)period\b[^\n]*\n(?:[^\n]*? )??({DAY})\s*(?:to|-)\s*({DAY})"
        ))
    });
    let mut found = PERIOD.captures_iter(text).chain(BELOW.captures_iter(text));
    found.find_map(|c| {
        let end = day(&c[2])?.date()?;
        let start = day(&c[1])?;
        let start = start.date().or_else(|| start.on_or_before(end))?;
        (start <= end).then_some((start, end))
    })
}
