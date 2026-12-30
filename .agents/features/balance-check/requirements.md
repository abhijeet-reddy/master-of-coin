# Balance check: requirements

**GitHub issue**: [#328](https://github.com/abhijeet-reddy/master-of-coin/issues/328)
**Status**: Complete

## Problem

Drift detection compares single transactions in a date range. It doesn't answer "does this person's
balance match on both sides?", which is the question after adding or editing a split.

## Requirements

- [x] For each linked person, show the balance here, the provider's and the difference, per currency
- [x] Amounts are never converted before they are compared
- [x] Repayments count in the right direction
- [x] Someone missing from the provider's friends list still gets a balance, or "not available". Never 0
- [x] Explain a difference: only on the provider, only here, or linked with different amounts
- [x] Skipped splits are listed as a known reason, not as an error
- [x] Available through the API, so it can be checked after each write
- [x] Read-only: nothing is written to a provider

## Out of scope

- Fixing a difference. Sync, push and pull already do that, per transaction
- Checking on a schedule
