//! Reading PDF statements (#444, #446). Every statement here is made up.

mod accounts;
mod api;
mod pdf;
mod samples;

#[path = "../common/mod.rs"]
mod common;

use master_of_coin_backend::services::statement::{
    self, BalanceCheck, Statement, StatementBank, StatementError, command, isolated,
};
use std::path::Path;
use std::time::{Duration, Instant};

const READER: &str = env!("CARGO_BIN_EXE_master-of-coin-backend");

fn read_all(pages: &[&str]) -> Result<Vec<Statement>, StatementError> {
    statement::read(pdf::bytes(pdf::pages(pages)), None, None)
}

fn read(pages: &[&str]) -> Result<Statement, StatementError> {
    read_all(pages).map(|mut all| {
        assert_eq!(all.len(), 1);
        all.remove(0)
    })
}

/// `date title amount` per row.
fn rows(s: &Statement) -> Vec<String> {
    s.rows
        .iter()
        .map(|r| format!("{} {} {}", r.date, r.title, r.amount))
        .collect()
}

fn differs(closing: &str, credits: &str, debits: &str) -> BalanceCheck {
    BalanceCheck::Differs {
        closing: closing.parse().unwrap(),
        credits: Some(credits.parse().unwrap()),
        debits: Some(debits.parse().unwrap()),
        rows: vec![],
    }
}

/// `first day..last day`
fn days(s: &Statement) -> String {
    format!(
        "{}..{}",
        s.from.map(|d| d.to_string()).unwrap_or_default(),
        s.to
    )
}

#[test]
fn test_amex_rows_take_their_year_from_the_period_and_skip_the_terms() {
    let s = read(&samples::AMEX).unwrap();
    assert_eq!(s.bank, StatementBank::AmexIndia);
    assert_eq!(days(&s), "2025-12-20..2026-01-19");
    assert_eq!(
        rows(&s),
        [
            "2025-12-18 PAPER LANE STATIONERS PUNE -120000.00",
            "2025-12-29 PAYMENT RECEIVED. THANK YOU 5000.00",
            "2026-01-03 BLUE KETTLE CAFE PUNE -470.50",
            "2026-01-11 CORNER BOOKS ONLINE -4000.00",
            "2026-01-15 CORNER BOOKS ONLINE 120.00",
        ]
    );
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

#[test]
fn test_hdfc_reads_credits_and_descriptions_printed_above_their_row() {
    let s = read(&samples::HDFC).unwrap();
    assert_eq!(s.bank, StatementBank::Hdfc);
    assert_eq!(s.totals.closing, Some("2809.00".parse().unwrap()));
    assert_eq!(days(&s), "2026-11-15..2026-12-14");
    assert_eq!(
        rows(&s),
        [
            "2026-11-18 PAYMENT RECEIVED BY UPI 12000.00",
            "2026-11-20 BLUE KETTLE CAFE PUNE -210.00",
            "2026-11-24 GREEN BASKET GROCERS WITH A VERY LONG NAME -3000.00",
            "2026-11-25 CORNER BOOKS REFUND 500.00",
            "2026-12-14 LATE FEE -99.00",
        ]
    );
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

#[test]
fn test_icici_leaves_serial_numbers_and_points_out() {
    let s = read(&samples::ICICI).unwrap();
    assert_eq!(s.bank, StatementBank::Icici);
    assert_eq!(days(&s), "2026-11-15..2026-12-14");
    assert_eq!(
        rows(&s),
        [
            "2026-11-18 UPI Payment received 2000.00",
            "2026-11-20 BLUE KETTLE CAFE PUNE IN -210.00",
            "2026-11-24 SKYLINE AIRLINES DELHI IN -4100.00",
        ]
    );
    assert_eq!(s.totals.opening, Some("1500.00".parse().unwrap()));
    assert_eq!(s.totals.closing, Some("3810.00".parse().unwrap()));
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

#[test]
fn test_icici_without_the_summary_line_has_nothing_to_check_against() {
    let old = samples::ICICI[0].replace(
        "Total Amount due Previous Balance Purchases / Charges Cash Advances Payments / Credits\n= + + -",
        "Total Amount due",
    );
    let s = read(&[&old]).unwrap();
    assert_eq!(s.totals.closing, Some("3810.00".parse().unwrap()));
    assert_eq!(s.check(), BalanceCheck::NotPrinted);
}

#[test]
fn test_indusind_reads_amounts_below_one_rupee() {
    let s = read(&samples::INDUSIND).unwrap();
    assert_eq!(s.bank, StatementBank::Indusind);
    assert_eq!(days(&s), "..2026-12-14");
    assert_eq!(
        rows(&s),
        [
            "2026-11-18 PAYMENT THANK YOU PAYMENTS 1500.00",
            "2026-11-20 CORNER PHARMACY PUNE IN MEDICAL -1260.00",
            "2026-11-21 INTEREST ADJUSTMENT CHARGES -0.50",
        ]
    );
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

#[test]
fn test_sbi_puts_undated_tax_on_the_statement_date() {
    let s = read(&samples::SBI).unwrap();
    assert_eq!(s.bank, StatementBank::SbiCard);
    assert_eq!(days(&s), "2026-11-11..2026-12-10");
    assert_eq!(
        rows(&s),
        [
            "2026-11-18 PAYMENT RECEIVED 5000.00",
            "2026-11-20 PAPER LANE STATIONERS PUNE IN -1499.00",
            "2026-11-28 SKYLINE AIRLINES DELHI IN -5380.50",
            "2026-12-10 LATE FEE -100.00",
            "2026-12-10 GST on fees and interest -18.00",
        ]
    );
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

#[test]
fn test_yes_bank_joins_a_description_that_starts_on_the_line_above() {
    let s = read(&samples::YES).unwrap();
    assert_eq!(s.bank, StatementBank::YesBank);
    assert_eq!(days(&s), "2026-11-15..2026-12-14");
    assert_eq!(
        rows(&s),
        [
            "2026-11-20 PAYMENT RECEIVED 900.00",
            "2026-11-21 BLUE KETTLE CAFE PUNE -330.00",
            "2026-11-24 GREEN BASKET GROCERS KORAMANGALA BRANCH -1000.00",
            "2026-11-25 BLUE KETTLE CAFE REFUND 50.00",
            "2026-11-26 REVERSAL OF A MARKUP FEE ON A PURCHASE ABROAD 7.25",
        ]
    );
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

#[test]
fn test_the_period_is_found_below_its_label() {
    let yes = samples::YES[0]
        .replace("Statement Period : 15/11/2026 To 14/12/2026\n", "")
        .replace(
            "Current Purchases / Cash Advance & Other Charges :",
            samples::YES_PERIOD_BELOW,
        );
    let s = read(&[&yes]).unwrap();
    assert_eq!(days(&s), "2026-11-15..2026-12-14");
    assert_eq!(s.check(), BalanceCheck::AddsUp);

    let indusind = samples::INDUSIND[0].replace(
        "Date Transaction Details|||Amount (in Rs)",
        "Statement Period\nReward\nDate Transaction Details|||Amount (in Rs)\nPoints 15/11/2026 To 14/12/2026",
    );
    let s = read(&[&indusind]).unwrap();
    assert_eq!(days(&s), "2026-11-15..2026-12-14");
    assert_eq!(s.rows.len(), 3);
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

#[test]
fn test_yes_bank_opens_at_zero_when_nothing_was_owed() {
    for text in [
        samples::YES_FROM_ZERO.to_string(),
        samples::YES_FROM_ZERO.replace(":\nRs. 90,000.00 Rs. 0.00", ": Rs. 0.00"),
    ] {
        let s = read(&[&text]).unwrap();
        assert_eq!(s.totals.opening, Some("0.00".parse().unwrap()));
        assert_eq!(s.totals.debits, Some("330.00".parse().unwrap()));
        assert_eq!(s.totals.credits, Some("0.00".parse().unwrap()));
        assert_eq!(s.check(), BalanceCheck::AddsUp);
    }
}

#[test]
fn test_a_missing_row_shows_as_a_difference() {
    let short = samples::SBI[0].replace("20 Nov 26 PAPER LANE", "PAPER LANE");
    let s = read(&[&short]).unwrap();
    assert_eq!(s.check(), differs("-1499.00", "0", "-1499.00"));
}

#[test]
fn test_a_purchase_and_its_refund_both_missing_is_a_difference() {
    let short = samples::SBI[0].replace("5,000.00 5,000.00 6,879.50", "5,000.00 5,250.00 7,129.50");
    let s = read(&[&short]).unwrap();
    assert_eq!(s.check(), differs("0", "-250.00", "-250.00"));
}

#[test]
fn test_an_amount_due_rounded_to_the_rupee_still_adds_up() {
    let rounded = samples::SBI[0].replace("118.00 6,997.50", "118.00 6,998.00");
    assert_eq!(read(&[&rounded]).unwrap().check(), BalanceCheck::AddsUp);
    // Without the rounding, paise that differ are a difference.
    let off = samples::SBI[0].replace("118.00 6,997.50", "118.00 6,997.70");
    assert_eq!(read(&[&off]).unwrap().check(), differs("-0.20", "0", "0"));
}

#[test]
fn test_another_banks_name_in_a_description_does_not_confuse() {
    let paid = samples::SBI[0].replace(
        "PAYMENT RECEIVED",
        "ICICI Bank HDFC Bank statement date total amount due",
    );
    assert_eq!(read(&[&paid]).unwrap().bank, StatementBank::SbiCard);
}

#[test]
fn test_what_is_not_a_statement_is_not_guessed_at() {
    let bill = "
Green Electricity Co.
Bill date 14/12/2026
18/11/2026 Units used|||1,499.00
";
    assert_eq!(read(&[bill]), Err(StatementError::NotRecognised));
    let bare = "SBI Card\nACCOUNT SUMMARY";
    let bank = StatementBank::SbiCard;
    assert_eq!(read(&[bare]), Err(StatementError::NewLayout { bank }));
}

#[test]
fn test_a_chosen_bank_reads_its_own_statements_only() {
    for bank in StatementBank::ALL {
        for other in StatementBank::ALL {
            let got = statement::read(pdf::bytes(samples::of(bank)), None, Some(other));
            if bank == other {
                assert!(got.unwrap().iter().all(|s| s.bank == bank));
            } else {
                assert_eq!(
                    got,
                    Err(StatementError::NotThisBank { bank: other }),
                    "{bank:?} read as {other:?}"
                );
            }
        }
    }
}

#[test]
fn test_locked_statements_open_with_their_password_only() {
    for lock in [pdf::Lock::Rc4, pdf::Lock::Aes128] {
        let file = pdf::locked(samples::of(StatementBank::SbiCard), "open sesame", lock);
        let open = |p| statement::read(file.clone(), p, None);
        assert_eq!(open(None), Err(StatementError::Locked));
        assert_eq!(open(Some("sesame")), Err(StatementError::WrongPassword));
        assert_eq!(open(Some("open sesame")).unwrap()[0].rows.len(), 5);
    }
}

#[test]
fn test_files_that_hold_no_statement_say_why() {
    let blank = pdf::bytes(pdf::pages(&[""]));
    assert_eq!(
        statement::read(blank, None, None),
        Err(StatementError::NoText)
    );
    let long = pdf::bytes(pdf::pages(&["page"; 61]));
    assert_eq!(
        statement::read(long, None, None),
        Err(StatementError::TooManyPages { found: 61, max: 60 })
    );
    for junk in [&b""[..], b"%PDF-1.7", b"date,title,amount\n"] {
        assert_eq!(
            statement::read(junk.to_vec(), None, None),
            Err(StatementError::Damaged)
        );
    }
}

/// A damaged upload may read, or say what is wrong. It may not panic or hang.
#[test]
fn test_damaged_files_never_panic() {
    let whole = pdf::bytes(samples::of(StatementBank::SbiCard));
    for part in 1..40 {
        let cut = whole[..whole.len() * part / 40].to_vec();
        let _ = statement::read(cut, None, None);
        let mut bent = whole.clone();
        for (i, b) in bent.iter_mut().enumerate() {
            if i % 97 == part {
                *b = b.wrapping_add(part as u8);
            }
        }
        let _ = statement::read(bent, None, None);
    }
}

#[tokio::test]
async fn test_the_reader_process_gives_the_same_answers() {
    let ask = async |file: Vec<u8>, password: Option<&str>, bank| {
        isolated::read(Path::new(READER), &file, password.map(String::from), bank)
            .await
            .unwrap()
    };
    let bank = StatementBank::Hdfc;
    let open = pdf::bytes(samples::of(bank));
    let locked = || pdf::locked(samples::of(bank), "TEST0101", pdf::Lock::Rc4);
    let here = statement::read(open.clone(), None, None);
    assert_eq!(ask(open.clone(), None, None).await, here);
    assert_eq!(ask(locked(), None, None).await, Err(StatementError::Locked));
    assert_eq!(
        ask(locked(), Some("no"), None).await,
        Err(StatementError::WrongPassword)
    );
    assert_eq!(ask(locked(), Some("TEST0101"), None).await, here);
    let other = StatementBank::Icici;
    assert_eq!(
        ask(open, None, Some(other)).await,
        Err(StatementError::NotThisBank { bank: other })
    );
    assert_eq!(
        ask(b"not a pdf".to_vec(), None, None).await,
        Err(StatementError::Damaged)
    );
}

#[tokio::test]
async fn test_files_built_to_exhaust_the_reader_are_stopped() {
    let limit = Duration::from_secs(2);
    let ask = async |file: Vec<u8>| {
        isolated::read_within(limit, Path::new(READER), &file, None, None)
            .await
            .unwrap()
    };
    let started = Instant::now();
    // 200 MB of page in a file of 200 kB, against a limit on memory.
    assert_eq!(ask(pdf::bomb(200)).await, Err(StatementError::TooComplex));
    // A page that would take years to draw.
    assert_eq!(ask(pdf::nested(20)).await, Err(StatementError::TooComplex));
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[test]
fn test_a_masked_line_keeps_its_shape_and_nothing_else() {
    assert_eq!(
        command::mask("18 Nov 26 PAPER LANE PUNE 1,499.00 D"),
        "99 Nov 99 xxxxx xxxx xxxx 9,999.99 D"
    );
    assert_eq!(
        command::mask("Statement Date : 14/12/2026"),
        "Statement Date : 99/99/9999"
    );
    assert_eq!(
        command::mask("Txn Date Narration Withdrawals AXIS B/F"),
        "Txn Date Narration Withdrawals AXIS B/F"
    );
}
