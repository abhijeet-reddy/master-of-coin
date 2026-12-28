# Dashboard progressive loading: design

**Requirements**: [requirements.md](./requirements.md)
**GitHub Issue**: [#54](https://github.com/abhijeet-reddy/master-of-coin/issues/54)
**Date**: 2026-12-28

## Section endpoints

| Section                      | Endpoint                                  | Query key                         |
| ---------------------------- | ----------------------------------------- | --------------------------------- |
| Net worth                    | `GET /analytics/net-worth` (new)          | `keys.analytics.netWorthTotal`    |
| Spend by category, Top spend | `GET /analytics/category-breakdown` (new) | `keys.analytics.categorySpend`    |
| Budgets                      | `GET /budgets`                            | `keys.budgets.list()`             |
| Recent activity              | `GET /transactions?limit=10`              | `keys.transactions.list({limit})` |

- The new endpoints need Transactions read, like the other analytics routes.
- Net worth has its own endpoint because the last point of the history leaves out future-dated transactions, which the headline figure counts.
- Budgets and recent activity reuse existing endpoints, so the panel, the status strip and the Budgets page share one cache entry.

## What each write refetches

| Write                   | Refetches                                                      |
| ----------------------- | -------------------------------------------------------------- |
| Transaction             | Transactions, accounts, analytics, people, budgets, split sync |
| Budget or range         | Budgets                                                        |
| Account                 | Accounts, analytics, budgets, transactions                     |
| Category                | Categories, transactions, budgets, analytics                   |
| Person added or deleted | People                                                         |
| Person edited           | People, transactions (split names)                             |
| Debt settled            | People, transactions, accounts, analytics, budgets             |

The issue lists only budgets and recent transactions as affected by a new transaction. It also changes net worth and category spend, so those refetch too, each on its own.
