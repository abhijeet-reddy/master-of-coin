# Budgets on several categories and accounts: requirements

**GitHub Issue**: [#39 - Support multiple categories and accounts in budget filters](https://github.com/abhijeet-reddy/master-of-coin/issues/39)
**Date**: 2026-12-28
**Status**: Approved

## Summary

A budget could count one category or everything, and one account or everything. It can now count any set of categories and any set of accounts.

## Acceptance Criteria

- [x] `category_ids` and `account_ids` accept arrays of UUIDs
- [x] Spending is summed across every selected category and account
- [x] The budget form picks several categories and several accounts
- [x] Budgets stored with a single `category_id` or `account_id` keep working

## Out of Scope

- Counting only uncategorised transactions
- Leaving categories out ("everything except")
