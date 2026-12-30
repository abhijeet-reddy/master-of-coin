# Default accounts: requirements

**GitHub Issue**: [#42](https://github.com/abhijeet-reddy/master-of-coin/issues/42)
**Date**: 2026-12-30
**Status**: Complete

## Summary

A pulled expense went to the newest non-debt account of its currency, whichever that was, and a new transaction started with no account. The user can now choose one account per currency for both. The rest of #42 (currency, date and number formats saved on the server) shipped with UI v2.

## Acceptance Criteria

- [x] One default account per currency, saved on the server
- [x] Pulling an expense the user paid uses the default for its currency, and the old rule when there is none
- [x] A new transaction starts on the default account of the default currency
- [x] Settings > Preferences reads and writes the choice

## Out of Scope

- Theme: it stays in the browser, because it is per device (UI v2 design, 3.2)
- Expenses somebody else paid: they stay in the debt account
