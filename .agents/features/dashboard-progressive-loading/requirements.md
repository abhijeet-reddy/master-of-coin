# Dashboard progressive loading: requirements

**GitHub Issue**: [#54](https://github.com/abhijeet-reddy/master-of-coin/issues/54)
**Date**: 2026-12-28
**Status**: Complete

## Summary

Net worth, recent activity, budgets and the category panels all waited for one `GET /dashboard` response, so the slowest part held up the rest, and every write refetched all of it. Each section now loads on its own.

## Acceptance Criteria

- [x] Each dashboard section loads, fails and retries on its own
- [x] Each section has its own skeleton
- [x] Sections appear as their data arrives
- [x] A write refetches only the sections it changes
- [x] The Budgets page reads budgets without the dashboard
- [x] Every section shows the same figures as before

## Out of Scope

- Removing `GET /dashboard`: API key clients can still use it
