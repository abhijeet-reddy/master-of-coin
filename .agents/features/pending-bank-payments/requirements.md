# Pending bank payments: requirements

**GitHub Issue**: [#368](https://github.com/abhijeet-reddy/master-of-coin/issues/368)
**Date**: 2026-12-31
**Status**: Complete

## Summary

A bank's balance can already include a payment that is still pending, while a sync returns settled transactions only. The account page then said the ledger and the bank disagree, and syncing again didn't help. Pending payments are now shown and left out of that comparison.

## Acceptance Criteria

- [x] A difference fully explained by pending payments shows as in sync, with the pending amount and count
- [x] A difference partly explained shows only the remainder
- [x] A pending payment that settles or disappears leaves the list on the next refresh
- [x] A pending payment already in the ledger isn't counted twice
- [x] A pending payment can be imported from the import list, where it starts unticked, and becomes a normal transaction
- [x] Unsupported or failed pending requests are shown as unavailable, and the balance still loads
- [x] The time of the bank data is shown
- [x] "In sync" is never claimed when the bank's figures don't tell whether its balance counts pending payments

## Out of Scope

- A pending tag on transactions, and anything special when an imported payment settles or changes. The bank gives a settled payment a new id, so the next sync lists it as new; the user decided to import it early and can correct it.
