//! Bank account statements (#446): every row prints the balance after it.

use super::{days, pdf, read, read_all, rows, samples};
use master_of_coin_backend::services::statement::{
    self, BalanceCheck, StatementBank, StatementError,
};

/// The figures that differ, and the rows whose balance doesn't follow.
fn off(check: BalanceCheck) -> (String, Option<String>, Option<String>, Vec<usize>) {
    let BalanceCheck::Differs {
        closing,
        credits,
        debits,
        rows,
    } = check
    else {
        panic!("{check:?}");
    };
    let text = |n: bigdecimal::BigDecimal| n.normalized().to_string();
    (text(closing), credits.map(text), debits.map(text), rows)
}

#[test]
fn test_axis_reads_wrapped_descriptions_over_two_pages() {
    let s = read(&samples::AXIS_ACCOUNT).unwrap();
    assert_eq!(s.bank, StatementBank::AxisAccount);
    assert_eq!(s.account.as_deref(), Some("1234"));
    assert_eq!(days(&s), "2026-12-01..2026-12-31");
    assert_eq!(
        rows(&s),
        [
            "2026-12-01 UPI/P2M/BLUE KETTLE CAFE -250.00",
            "2026-12-03 NEFT/GREEN BASKET GROCERS REFUND OF AN ORDER PLACED IN NOVEMBER 1200.00",
            "2026-12-05 CORNER BOOKS INR 1,200.00 000123 SECOND LINE OF THE SAME ROW -1200.00",
            "2026-12-31 INTEREST 12.50",
        ]
    );
    assert_eq!(s.totals.opening, Some("10000.00".parse().unwrap()));
    assert_eq!(s.totals.credits, Some("1212.50".parse().unwrap()));
    assert_eq!(s.totals.debits, Some("1450.00".parse().unwrap()));
    assert_eq!(s.rows[3].balance, Some("9762.50".parse().unwrap()));
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

#[test]
fn test_a_month_without_transactions_is_read() {
    let s = read(&[samples::AXIS_ACCOUNT_EMPTY]).unwrap();
    assert_eq!(s.rows, []);
    assert_eq!(days(&s), "2026-12-01..2026-12-31");
    assert_eq!(s.check(), BalanceCheck::AddsUp);

    let file = pdf::bytes(pdf::pages(&[samples::AXIS_ACCOUNT_EMPTY]));
    let bank = StatementBank::AxisAccount;
    let chosen = statement::read(file, None, Some(bank)).unwrap();
    assert_eq!(chosen, [s]);
}

/// Money moved, so there are rows, and saying there are none would lose them.
#[test]
fn test_rows_in_an_unknown_form_are_not_an_empty_month() {
    let bank = StatementBank::AxisAccount;
    let moved = samples::AXIS_ACCOUNT_EMPTY
        .replace("Opening\tBalance|||9,762.50", "Opening\tBalance|||9,000.00")
        .replace("0.00|0.00", "0.00|762.50");
    assert_eq!(read(&[&moved]), Err(StatementError::NewLayout { bank }));

    let short_dates = samples::HDFC_ACCOUNT.map(|p| p.replace("/12/2026", "/12/26"));
    let pages = short_dates.each_ref().map(String::as_str);
    let bank = StatementBank::HdfcAccount;
    assert_eq!(read(&pages), Err(StatementError::NewLayout { bank }));
}

#[test]
fn test_hdfc_keeps_a_value_date_out_of_the_rows() {
    let s = read(&samples::HDFC_ACCOUNT).unwrap();
    assert_eq!(s.bank, StatementBank::HdfcAccount);
    assert_eq!(s.account.as_deref(), Some("5678"));
    assert_eq!(days(&s), "2026-12-01..2026-12-31");
    assert_eq!(
        rows(&s),
        [
            "2026-12-02 UPI-BLUE KETTLE CAFE-CAFE@EXAMPLE 0000000001-UPI REF 0000000001 -300.00",
            "2026-12-05 NEFT CR-PAPER LANE STATIONERS SALARY DECEMBER 40000.00",
            "2026-12-06 ATM WITHDRAWAL -2000.00",
            "2026-12-20 CORNER PHARMACY -700.00",
        ]
    );
    assert_eq!(s.totals.opening, Some("5000.00".parse().unwrap()));
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

#[test]
fn test_icici_keeps_the_accounts_of_one_file_apart() {
    let all = read_all(&samples::ICICI_ACCOUNTS).unwrap();
    let [first, second] = all.as_slice() else {
        panic!("{} accounts", all.len());
    };
    assert_eq!(first.bank, StatementBank::IciciAccount);
    assert_eq!(first.account.as_deref(), Some("1234"));
    assert_eq!(days(first), "2026-12-01..2026-12-31");
    assert_eq!(
        rows(first),
        [
            "2026-12-03 UPI/BLUE KETTLE CAFE/CAFE@EXAMPLE /LUNCH/0000000001 -150.00",
            "2026-12-10 NEFT-PAPER LANE STATIONERS SALARY 30000.00",
            "2026-12-15 CMS CORNER PHARMACY -850.00",
        ]
    );
    assert_eq!(first.totals.credits, Some("30000.00".parse().unwrap()));
    assert_eq!(first.check(), BalanceCheck::AddsUp);

    assert_eq!(second.account.as_deref(), Some("5678"));
    assert_eq!(rows(second), ["2026-12-30 INTEREST 4.00"]);
    assert_eq!(second.check(), BalanceCheck::AddsUp);
}

/// Two accounts that stand at the same balance are still two.
#[test]
fn test_accounts_with_equal_balances_are_not_joined() {
    let pages = samples::ICICI_ACCOUNTS.map(|p| {
        p.replace("B/F|||500.00", "B/F|||31,000.00")
            .replace("504.00", "31,004.00")
    });
    let all = read_all(&pages.each_ref().map(String::as_str)).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].totals.opening, Some("31000.00".parse().unwrap()));
    assert_eq!(all[1].check(), BalanceCheck::AddsUp);
}

#[test]
fn test_icici_adds_the_totals_of_an_accounts_pages_together() {
    let first = [
        "2026-12-03 BLUE KETTLE CAFE -150.00",
        "2026-12-10 SALARY 30000.00",
        "2026-12-15 CORNER PHARMACY -850.00",
        "2026-12-20 CORNER BOOKS REFUND 40.00",
    ];
    let s = read(&samples::ICICI_PAGE_TOTALS).unwrap();
    assert_eq!(s.account.as_deref(), Some("1234"));
    assert_eq!(rows(&s), first);
    assert_eq!(s.totals.opening, Some("2000.00".parse().unwrap()));
    assert_eq!(s.totals.credits, Some("30040.00".parse().unwrap()));
    assert_eq!(s.totals.debits, Some("1000.00".parse().unwrap()));
    assert_eq!(s.totals.closing, Some("31040.00".parse().unwrap()));
    assert_eq!(s.check(), BalanceCheck::AddsUp);

    // Another account after it is still one of its own.
    let [one, two] = samples::ICICI_PAGE_TOTALS;
    let other = samples::ICICI_ACCOUNTS[1];
    let other = &other[other.find("Statement of Transactions").unwrap()..];
    let all = read_all(&[one, two, other]).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0], s);
    assert_eq!(all[1].account.as_deref(), Some("5678"));
    assert_eq!(rows(&all[1]), ["2026-12-30 INTEREST 4.00"]);
    assert_eq!(all[1].check(), BalanceCheck::AddsUp);
}

/// Some rows have no space between the date and the description.
#[test]
fn test_icici_reads_a_date_that_touches_its_description() {
    let plain = read(&samples::ICICI_PAGE_TOTALS).unwrap();
    for dates in [
        &["10-12-2026 "][..],
        &["03-12-2026 ", "10-12-2026 ", "15-12-2026 ", "20-12-2026 "],
    ] {
        let glued = samples::ICICI_PAGE_TOTALS.map(|p| {
            dates
                .iter()
                .fold(p.to_string(), |p, d| p.replace(d, d.trim_end()))
        });
        assert_ne!(glued, samples::ICICI_PAGE_TOTALS);
        let s = read(&glued.each_ref().map(String::as_str)).unwrap();
        assert_eq!(s, plain);
        assert_eq!(s.check(), BalanceCheck::AddsUp);
    }

    // A value date in a description is not a row.
    let valued = samples::ICICI_PAGE_TOTALS.map(|p| {
        p.replace(
            "31,850.00\nTotal",
            "31,850.00\n09-12-2026VALUE DATE OF 30,000.00\nTotal",
        )
    });
    let s = read(&valued.each_ref().map(String::as_str)).unwrap();
    assert_eq!(s.rows.len(), 4);
    assert_eq!(s.rows[1].title, "SALARY 09-12-2026VALUE DATE OF 30,000.00");
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

#[test]
fn test_icici_divides_descriptions_around_the_middle_of_a_row() {
    let s = read(&[samples::ICICI_CLOSE_ROWS]).unwrap();
    assert_eq!(
        rows(&s),
        [
            "2026-12-03 UPI/GREEN BASKET/BASKET@EXAMPLE /ORDER/Example Bank /REF000000A1/ -150.00",
            "2026-12-10 UPI/PAPER LANE/LANE@EXAMPLE /REF000000B2/ 30000.00",
            "2026-12-12 ATM WITHDRAWAL -850.00",
            "2026-12-15 UPI/CORNER PHARMACY /MEDICINE /REF000000C3/ -100.00",
        ]
    );
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

/// The samples of HDFC accounts don't name the bank. Its branch codes can be in any bank's
/// payments, here with every other word its reader looks for.
#[test]
fn test_hdfc_is_known_without_its_name_and_not_by_a_payment() {
    assert!(
        samples::HDFC_ACCOUNT
            .iter()
            .all(|p| !p.to_lowercase().contains("hdfc bank"))
    );
    let bank =
        |pages: [String; 2]| read_all(&pages.each_ref().map(String::as_str)).unwrap()[0].bank;
    const PAID: &str = "HDFC0000000 ACCOUNT DETAILS NARRATION WITHDRAWAL DEPOSIT CLOSING BALANCE";
    let axis = samples::AXIS_ACCOUNT.map(|p| p.replace("SECOND LINE OF THE SAME ROW", PAID));
    assert!(axis[0].contains(PAID));
    assert_eq!(bank(axis), StatementBank::AxisAccount);
    let icici = samples::ICICI_ACCOUNTS.map(|p| p.replace("/LUNCH/0000000001", PAID));
    assert!(icici[0].contains(PAID));
    assert_eq!(bank(icici), StatementBank::IciciAccount);
}

/// The printed amount is the same in both columns' place, so only the balance can tell.
#[test]
fn test_the_balance_decides_which_way_money_went() {
    let swapped = samples::AXIS_ACCOUNT.map(|p| p.replace("|250.00||", "||250.00|"));
    let s = read(&swapped.each_ref().map(String::as_str)).unwrap();
    assert_eq!(s.rows[0].amount.to_string(), "-250.00");
    assert_eq!(s.check(), BalanceCheck::AddsUp);

    let overdrawn = samples::AXIS_ACCOUNT_EMPTY
        .replace(
            "Closing\tBalance|||9,762.50",
            "04-12-2026 RENT|10,000.00||237.50 Dr\nClosing\tBalance|||-237.50",
        )
        .replace("|0.00|0.00", "|10,000.00|0.00");
    let s = read(&[&overdrawn]).unwrap();
    assert_eq!(s.rows[0].amount.to_string(), "-10000.00");
    assert_eq!(s.totals.closing, Some("-237.50".parse().unwrap()));
    assert_eq!(s.check(), BalanceCheck::AddsUp);
}

#[test]
fn test_a_missing_row_is_found_by_the_running_balance() {
    let short = samples::HDFC_ACCOUNT.map(|p| p.replace("06/12/2026 ATM", "ATM"));
    let s = read(&short.each_ref().map(String::as_str)).unwrap();
    assert_eq!(s.rows.len(), 3);
    assert_eq!(off(s.check()), ("2000".into(), None, None, vec![3]));
}

/// The totals agree with the rows, and still one row can't be right.
#[test]
fn test_every_row_is_checked_and_not_only_the_totals() {
    let odd = samples::HDFC_ACCOUNT.map(|p| p.replace("0.00|4,700.00", "0.00|4,600.00"));
    let s = read(&odd.each_ref().map(String::as_str)).unwrap();
    assert_eq!(s.rows[0].amount.to_string(), "-300.00");
    assert_eq!(off(s.check()), ("0".into(), None, None, vec![1, 2]));
}

#[test]
fn test_cards_and_accounts_of_one_bank_are_told_apart() {
    for bank in StatementBank::ALL {
        let got = statement::read(pdf::bytes(samples::of(bank)), None, None).unwrap();
        assert!(got.iter().all(|s| s.bank == bank), "{bank:?}");
    }
    // A card bill paid from the account names another bank.
    let paid = samples::AXIS_ACCOUNT.map(|p| {
        p.replace(
            "SECOND LINE OF THE SAME ROW",
            "ICICI BANK CARD AMERICAN EXPRESS STATEMENT DATE TOTAL AMOUNT DUE",
        )
    });
    let s = read(&paid.each_ref().map(String::as_str)).unwrap();
    assert_eq!(s.bank, StatementBank::AxisAccount);
    assert_eq!(s.rows.len(), 4);
}
