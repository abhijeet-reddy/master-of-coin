# Payment Type: Requirements

**GitHub Issue**: [#364 - Add a Payment type for money between you and other people](https://github.com/abhijeet-reddy/master-of-coin/issues/364)
**Date**: 2026-12-31
**Status**: Done. Approved by the owner on 2026-12-31, including turning existing money in that is split in full into payments

## Summary

A Payment is money passing between the user and another person. The form asks who sent or received it and whose balance it settles, instead of asking for an expense split.

## Acceptance Criteria

- [x] Record a payment from one person, for one person on behalf of another, and for several people.
- [x] Record money sent to one person on behalf of another.
- [x] Amounts that don't add up are refused by the form and the server.
- [x] Each balance changes by the assigned amount, in the right direction and currency.
- [x] Linked people are synced once, with the right share each. Unlinked people stay in MOC only.
- [x] An imported row can be marked as a payment without creating a second transaction.
- [x] Payments are left out of income, spending and budgets.
- [x] Editing, deleting and restoring a payment keeps balances and providers correct.
- [x] Existing transactions and balances are unchanged after the upgrade.

## Out of Scope

- What the people involved owe each other.
- A payment that doesn't touch an account of the user's own ("Someone else paid" stays as it is).
- A Payment button inside the import review.
