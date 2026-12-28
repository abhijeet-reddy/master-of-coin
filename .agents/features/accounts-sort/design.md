# Accounts sort control: design

**Requirements**: [requirements.md](./requirements.md)
**GitHub Issue**: [#93](https://github.com/abhijeet-reddy/master-of-coin/issues/93)
**Date**: 2026-12-28

## API

`AccountResponse` gains `created_at`. The column already exists, so there is no migration.

## Ordering

`sortAccounts(list, by, base, rates)` in `accountsModel.ts` is the only place that orders accounts on this page. It applies inside each type group and to the archived list.

| Sort      | Order                                                                      |
| --------- | -------------------------------------------------------------------------- |
| `balance` | Largest first, converted to the base currency with the page's own rates    |
| `created` | Newest first                                                               |
| `name`    | A to Z                                                                     |

- Liability types rank by the amount owed, so the largest debt comes first.
- An account whose currency has no rate cannot be ranked, so it goes last.
- Ties fall back to the name.

Conversion matches the group totals and the "approx." line on each card, which already use the base currency.

## UI

`SortBar` sits between the overview panels and the groups. It uses the shared `Select`, like the People page. When balances in several currencies are compared, it says which currency they are compared in. The value lives in `?sort=`, left out of the URL when it is the default.
