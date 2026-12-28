# Accounts sort control: requirements

**GitHub Issue**: [#93 - Add sort control to the accounts list UI (default: balance)](https://github.com/abhijeet-reddy/master-of-coin/issues/93)
**Date**: 2026-12-28
**Status**: Draft (one open question)

## Summary

The accounts page lists accounts by name inside each type group. With many accounts, finding the largest or the newest means reading every card. A sort control does that ordering.

## Acceptance Criteria

- [x] Sort by balance, creation date or name
- [x] Balance is the default
- [x] The choice survives a reload and can be linked (`?sort=`)
- [x] Mixed currencies follow one stated rule
- [ ] The owner confirms the mixed-currency rule

## Out of Scope

- Removing the type groups: sorting works inside each group
- Sorting account pickers in other forms

## Open Questions

- Mixed currencies: compare balances converted to the base currency (built), or keep currencies apart and sort inside each one? The issue leaves this to the owner.
