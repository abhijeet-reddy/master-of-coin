# Divide One Payment into Several Categories: Requirements

## Summary

A supermarket payment of €50 can be €35 of groceries and €15 of grooming. One transaction can now
be divided into parts, each with its own category, amount and optional note (#348).

## Acceptance Criteria

- [x] Create, edit and remove parts on desktop and phone.
- [x] A total that doesn't add up is refused by the form and the server.
- [x] Budgets, reports and category filters count each part once, and overall totals are unchanged.
- [x] Transactions with one category behave as before, and no data migration changes them.
- [x] Deleting a category used by a part follows the same rule as for a whole transaction.
- [x] Trash and restore keep the parts.
- [x] Bank sync doesn't create a duplicate or drop the parts.
- [x] The form shows what is left to assign and can put it in the last part.
- [x] Splits with people stay on the whole payment. Transfers can't have parts.

## Out of Scope

- Dividing a row while reviewing an import. Import it, then divide it.
- Suggesting parts from a receipt or from earlier payments.
