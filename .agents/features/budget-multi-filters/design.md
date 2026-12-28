# Budgets on several categories and accounts: design

**Requirements**: [requirements.md](./requirements.md)
**GitHub Issue**: [#39](https://github.com/abhijeet-reddy/master-of-coin/issues/39)
**Date**: 2026-12-28

## Filters

`budgets.filters` is JSONB, so there is no migration.

| Stored                                | Counts                  |
| ------------------------------------- | ----------------------- |
| list missing, null or empty           | everything              |
| list with one or more ids             | those ids               |
| no list, `category_id` / `account_id` | that id (older budgets) |

- When a list is present it decides, and the single id is ignored.
- Categories and accounts combine with AND.
- A list that is not made of UUIDs is refused with 422 on create and update.
- Categories excluded from analysis leave budgets with no categories. A budget that names one counts it.

## Frontend

- `scopeOf` in `budgetScope.ts` is the only reader of the stored filters. The form always writes lists.
- `MultiCombobox` is the shared picker. Its first row clears the selection.
- `GET /transactions` answers 404 when any id is unknown, so the pace chart and the ledger leave out a deleted category or account while others remain. When none remain the ids are sent as they are, because sending none would mean everything.
