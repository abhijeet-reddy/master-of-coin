# Statement Import: Design

**Requirements**: [requirements.md](./requirements.md)
**GitHub Issues**: [#444](https://github.com/abhijeet-reddy/master-of-coin/issues/444), [#445](https://github.com/abhijeet-reddy/master-of-coin/issues/445), [#446](https://github.com/abhijeet-reddy/master-of-coin/issues/446)
**Date**: 2027-01-01

## 1. What the user sees

- **Before choosing:** the supported banks are listed under the account and the file.
- **Recognised:** the file becomes a card with the bank, the dates and the number of rows, and a Change button. Changing to a bank that isn't it says so and offers the way back.
- **Several accounts in one file:** the card asks which one to import. They are never mixed.
- **No transactions:** the card says so. It is not an error.
- **Locked:** the card asks for the password, as often as needed.
- **Not recognised:** MOC says so and lists the banks it reads. It never guesses.
- **Wrong account:** a statement can't go into an account in another currency.
- **New CSV columns:** the first lines of the file with the columns in use marked, the best guess filled in, and the rows as MOC will save them. A date order is asked only when the file doesn't settle it.
- **Known CSV columns:** the file card says which ones are used, with a Change button, and the next step is the review.
- **Review:** the same list and duplicate check as for a CSV. Above it, one line says the rows add up, or a table shows which total is off and by how much. For a bank account it also names the first row whose printed balance doesn't follow from the one before. It follows the amounts as they are edited, and it warns without blocking.

## 2. API

| Request | What it does |
| --- | --- |
| `POST /transactions/import/statement` | Multipart `file`, and optionally `password` and `bank`. Answers `{statement}`, `{accounts: [statement, ...]}` when the file holds several, or `{problem: {code, message}}`. A locked or unknown file is an answer (200), because the user goes on from there. Saves nothing. |
| `POST /transactions/import/check` | `{account_id, currency, rows}`. Answers like `import/parse`: rows with problems and likely duplicates marked. Refuses an account in another currency. |
| `GET /transactions/import/layouts` | The CSV columns the user has matched: `{header, columns}`, newest first. |
| `PUT /transactions/import/layouts` | Remembers one, in place of the one for the same header. |

Reading and checking are apart, so the file is read before an account is picked, the password is sent once, and a CSV's rows are checked the same way. `import/parse` and `bulk-create` are unchanged.

## 3. Reading a PDF

`backend/src/services/statement/`:

- `text.rs` turns the PDF into lines in reading order with `hayro-interpret`, which is written in Rust without unsafe code. Glyphs on about the same baseline are one line.
- `layouts/` has one reader per bank. Each names the words its statements always have. A bank's name can be a picture, so it only counts where the text is known to have it. A file is recognised when exactly one reader finds a statement in it. A new bank is a new file there.
- `StatementParser` in `csv_parser_service.rs` stays as it is for files that are only rows. A PDF statement also has a bank, a period, a currency and totals, and can be locked.

`Statement::check` compares opening - credits + debits with the closing balance, and the credits and debits with those printed. Less than one rupee is allowed when the closing balance is a whole number, because some banks round it. `checkBalance` in `lib/statement.ts` is the same rule for the rows being edited.

### Bank accounts

`layouts/account_table.rs` reads the table of a bank account. The reader of each bank gives it the headings, the form of a date and the order of the amount columns.

- **A row** starts with a date, with or without a space after it, and ends with an amount and a balance. A value date inside a description is not a row.
- **Direction** is what the running balance did. The column counts only where the balance doesn't settle it, and the check points that row out.
- **Descriptions** can stand around the line with the date. Where lines lie between two rows, the widest gap divides them. Without one they belong to the row above, except at ICICI: there a date stands in the middle of its description, so the row above ends as far below its date as it starts above it.
- **Accounts** have a number and an opening balance. An opening balance that repeats on a next page, or carries on from the last one, is the same account. So is a table with the same number and no opening balance, and then the totals of the pages are added together.
- **No rows** is accepted only when the closing balance equals the opening one or the totals are zero. Otherwise the layout is new to MOC, and it says so.
- **The check** also compares the change in the balance with the amount on every row, so two mistakes that cancel out are still found. Nothing is rounded.

## 4. Hostile files

A PDF can be built to use up memory or time. `isolated.rs` starts the server's own program again as `read-statement` for each file, one at a time:

- 72 MB of memory and 10 seconds, after which it is stopped. Uploads up to 5 MB, 60 pages and 500,000 characters.
- No environment, so none of the server's secrets. The password goes over a pipe, never as an argument.
- Images and scripts in the file are ignored. Nothing is written to disk, and neither text nor password is logged.

## 5. By hand

`STATEMENT_PASSWORD=... master-of-coin-backend read-statement file.pdf [--bank sbi_card] [--text | --masked]` prints what MOC reads from a file. `--masked` prints the layout with digits as 9 and unusual words as x, to work on a new layout without the statement itself.

## 6. Reading a CSV

The web app reads the file, so the preview follows each choice at once and shows exactly the rows that are sent to `import/check`. The server only remembers the columns (`csv_layouts`). In `frontend/src/features/transactions/lib/`:

- `csvTable.ts` finds the encoding, the separator, and the line with the column names.
- `csvValues.ts` reads single dates and amounts. Amounts stay text, so nothing is rounded.
- `csvColumns.ts` guesses the columns, works out the date order, and turns lines into rows.

Rules worth knowing:

- **Date order.** Each date is read in every order that gives a real day. If one order reads the whole column, that is it. Otherwise the user is asked. With a year of two digits, an order that makes the dates older than ten years or later than this year is not offered while another one fits. Only an order that was proven or picked is remembered, so 05/05/2026 teaches MOC nothing.
- **Decimal mark.** The one that reads most of the amounts. `12,50` is never read as 1250.
- **Direction.** Dr or Cr in the amount, or in a column that holds nothing else, goes before the sign.
- **No direction.** When no amount has a minus, a Dr or a Cr and no column says it, the matching step and the review say so. The review lists the rows that read like money in (payment received, refund, reversal, cashback) with a box to tick for each. Nothing changes without a tick. A ticked row goes to `import/check` again, because duplicates are found by the signed amount.
- **Guessing** looks only at lines with a date and an amount, so a long footer under a short month doesn't count.
- **Currency.** A symbol, a code, or a column named Currency. Without one it is the account's. Lines in another currency are left out and listed; a file that is all in another currency is refused.
- **Nothing is dropped silently.** Every line below the column names is a row or is listed with the reason, in the matching step and above the review.
- **Same columns** means the same names in the same order. A file without column names is matched each time.
- The fixed layout goes to `import/parse`, which now also reads `₹` and thousands separators.

## 7. Testing

- Server: a made-up PDF per layout, locked files (RC4 and AES), damaged files, a memory bomb and an endless page; the two requests from upload to checked rows.
- Web: reading CSV files and matching columns, the balance rules, and every state of the file card.
- Playwright: recognise, change, unlock, not recognised and the balance warning, and matching the columns of a CSV once, at phone and desktop widths.
