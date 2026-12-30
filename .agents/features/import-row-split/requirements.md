# Import Review: Split a Row with People: Requirements

## Summary

A shared expense or a repayment that arrives through a bank sync or a file had to be imported
first and split afterwards, one by one. Let the user add people and shares, or a split group,
while reviewing the rows (#367).

## Acceptance Criteria

- [x] A split can be added, changed and removed on a row of a bank sync and of a file import.
- [x] The same people or group can be put on every ticked row at once, shared equally per row.
      Each row can be changed afterwards.
- [x] Money coming in is "paid back" by the person. The review never asks what they owe.
- [x] A row is a transfer or a split, never both.
- [x] Shares above the row's amount are refused, and the row is named.
- [x] Equal shares follow the row's amount. Shares typed by hand stay and are checked again.
- [x] Rows with a split are marked, and the totals (others owe, paid back) show before importing.
- [x] Balances change by the right amount, direction and currency.
- [x] A failed row keeps the splits of the others, and its own for the retry.
- [x] Rows without a split import as before.
- [x] No provider entry is created that the user did not confirm.
- [x] Usable at phone width.

## Out of Scope

- Suggesting or making links to provider entries that already exist (#365).
- Guessing who a row was shared with.
- Rows linked to an existing transaction (#183): split that transaction instead.
