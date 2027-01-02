# Statement Import: Requirements

**GitHub Issues**: [#444 - Import statements from PDF](https://github.com/abhijeet-reddy/master-of-coin/issues/444), [#445 - CSV import: match columns so any bank's file works](https://github.com/abhijeet-reddy/master-of-coin/issues/445), [#446 - Import bank account statements from PDF](https://github.com/abhijeet-reddy/master-of-coin/issues/446)
**Date**: 2027-01-01
**Status**: Approved by the owner on 2027-01-01, one design for all three

## Summary

The import dialog takes a PDF statement of a credit card or a bank account as well as a CSV. MOC recognises the bank from the text in the file, opens a locked file with its password, and compares the rows with the totals the statement prints. For a CSV the user matches the columns once, and MOC remembers them.

## Acceptance Criteria

PDF (#444):

- [x] The design of the upload, recognised bank, password and "not recognised" states is approved before building.
- [x] Each supported layout has tests with made-up statements.
- [x] Right password, wrong password and leaving a locked file all work, and the password is in no log.
- [x] A damaged, oversized or non-statement PDF gives a clear message and doesn't slow or crash the server.
- [x] Rows that don't add up show the balance warning.
- [x] CSV import works as before.

CSV columns (#445):

- [x] Works with one amount column, separate debit and credit columns, reversed signs, thousands separators and `₹`.
- [x] Extra lines above the header row don't break it.
- [x] Dates such as 03/04/2026 are asked about, never guessed silently.
- [x] Files in the fixed layout (`id,time,merchant,type,amount,card`) import as before, without questions.
- [x] A file with the same columns opens in the review, and the choice can be changed.
- [x] A line that gives no row is listed with the reason.
- [x] A file that never says which rows are money in says so, and the user picks them.

Bank accounts (#446):

- [x] Each layout has tests with made-up statements.
- [x] Wrapped descriptions, an empty month, several pages and several accounts in one PDF are covered.
- [x] The running balance is checked on every row.
- [x] Card statements from the same banks are still recognised as cards.

## Supported PDF statements

Credit cards from American Express India, HDFC Bank, ICICI Bank, IndusInd Bank, SBI Card and Yes Bank. Bank accounts from Axis Bank, HDFC Bank and ICICI Bank.

## Out of Scope

- Scanned or photographed statements.
- Axis Bank credit cards.
- Sending a statement to any outside service.
