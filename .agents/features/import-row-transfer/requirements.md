# Import Review: Mark a Row as a Transfer — Requirements

## Summary

Money moved between the user's own accounts imports as income or spending and has to be
converted by hand afterwards. Let the user mark the row as a transfer in the import review,
for CSV and bank rows (#184).

## Acceptance Criteria

- [x] A marked row imports as one linked pair and is left out of income and spending totals.
- [x] The sign sets the direction: money out asks "To account", money in "From account".
- [x] The user can link a transaction already on the other account (nothing is created there)
      or create a new one, with a different amount or currency.
- [x] The bank link is kept, so the next sync shows the row as imported.
- [x] When the other account's bank later returns the same movement, it can be linked to the
      leg this import made (see `bank-import-link-existing`).
- [x] An uncategorised row gets the "Transfer" category, as in the transfer form. A category
      the user picked stays. A new leg takes the row's category, a linked one keeps its own.
- [x] A failure never leaves half a transfer, or a row without its bank link.

## Out of Scope

- Guessing which rows are transfers.
- Rows linked to an existing transaction (#183): convert that transaction instead.
