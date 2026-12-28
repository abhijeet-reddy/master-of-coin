# Accounts sort control: requirements

**GitHub Issue**: [#93 - Add sort control to the accounts list UI (default: balance)](https://github.com/abhijeet-reddy/master-of-coin/issues/93)
**Date**: 2026-12-28
**Status**: Approved

## Summary

The accounts page lists accounts by name inside each type group. With many accounts, finding the largest or the newest means reading every card. A sort control does that ordering.

## Acceptance Criteria

- [x] Sort by balance, creation date or name
- [x] Balance is the default
- [x] The choice survives a reload and can be linked (`?sort=`)
- [x] Mixed currencies follow one stated rule
- [x] The owner confirms the mixed-currency rule

## Out of Scope

- Removing the type groups: sorting works inside each group
- Sorting account pickers in other forms

## Decisions

- Mixed currencies: balances are compared after converting to the base currency. Confirmed by the owner on 2026-12-28.
