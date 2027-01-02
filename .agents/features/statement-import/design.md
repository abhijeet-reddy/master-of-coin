# Statement Import: Design

**Requirements**: [requirements.md](./requirements.md)
**GitHub Issues**: [#444](https://github.com/abhijeet-reddy/master-of-coin/issues/444), [#445](https://github.com/abhijeet-reddy/master-of-coin/issues/445)
**Date**: 2027-01-01

## 1. What the user sees

- **Before choosing:** the supported banks are listed under the account and the file.
- **Recognised:** the file becomes a card with the bank, the dates and the number of rows, and a Change button. Changing to a bank that isn't it says so and offers the way back.
- **Locked:** the card asks for the password, as often as needed.
- **Not recognised:** MOC says so and lists the banks it reads. It never guesses.
- **Wrong account:** a statement can't go into an account in another currency.
- **Review:** the same list and duplicate check as for a CSV. Above it, one line says the rows add up, or a table shows which total is off and by how much. It follows the amounts as they are edited, and it warns without blocking.

## 2. API

| Request | What it does |
| --- | --- |
| `POST /transactions/import/statement` | Multipart `file`, and optionally `password` and `bank`. Answers `{statement}` or `{problem: {code, message}}`. A locked or unknown file is an answer (200), because the user goes on from there. Saves nothing. |
| `POST /transactions/import/check` | `{account_id, currency, rows}`. Answers like `import/parse`: rows with problems and likely duplicates marked. Refuses an account in another currency. |

Reading and checking are apart, so the file is read before an account is picked, the password is sent once, and #445 can check its rows the same way. `import/parse` and `bulk-create` are unchanged.

## 3. Reading a PDF

`backend/src/services/statement/`:

- `text.rs` turns the PDF into lines in reading order with `hayro-interpret`, which is written in Rust without unsafe code. Glyphs on about the same baseline are one line.
- `layouts/` has one reader per bank. Each names the words its statements always have. A file is recognised when exactly one reader finds a statement in it. A new bank is a new file there.
- `StatementParser` in `csv_parser_service.rs` stays as it is for files that are only rows. A PDF statement also has a bank, a period, a currency and totals, and can be locked.

`Statement::check` compares opening - credits + debits with the closing balance, and the credits and debits with those printed. Less than one rupee is allowed when the closing balance is a whole number, because some banks round it. `checkBalance` in `lib/statement.ts` is the same rule for the rows being edited.

## 4. Hostile files

A PDF can be built to use up memory or time. `isolated.rs` starts the server's own program again as `read-statement` for each file, one at a time:

- 72 MB of memory and 10 seconds, after which it is stopped. Uploads up to 5 MB, 60 pages and 500,000 characters.
- No environment, so none of the server's secrets. The password goes over a pipe, never as an argument.
- Images and scripts in the file are ignored. Nothing is written to disk, and neither text nor password is logged.

## 5. By hand

`STATEMENT_PASSWORD=... master-of-coin-backend read-statement file.pdf [--bank sbi_card] [--text | --masked]` prints what MOC reads from a file. `--masked` prints the layout with digits as 9 and unusual words as x, to work on a new layout without the statement itself.

## 6. Testing

- Server: a made-up PDF per layout, locked files (RC4 and AES), damaged files, a memory bomb and an endless page; the two requests from upload to checked rows.
- Web: the balance rules, and every state of the file card.
- Playwright: recognise, change, unlock, not recognised and the balance warning, at phone and desktop widths.
