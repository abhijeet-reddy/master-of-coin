# Display currency: requirements

**GitHub Issue**: [#21 - Introduce multi currency toggle in header](https://github.com/abhijeet-reddy/master-of-coin/issues/21)

## Summary

The user can flip every amount into one currency from the header. Until now the only control was the default currency in Settings, which also changes what a stored budget limit means.

## Acceptance criteria

- [x] A currency menu in the header on every page, phones included
- [x] Picking a currency shows every amount in it: totals, charts, balances, transactions, budgets, debts
- [x] The recorded amount and the rate stay in reach, underneath or on hover
- [x] "Original" goes back to each amount in its own currency, with totals in the default currency
- [x] Only the view changes; nothing is written to the server
- [x] Remembered in this browser, forgotten on sign-out
- [x] Without rates the view stays as it was and says so

## Out of scope

- Rates on the day of each transaction. Today's rate is used, as in net worth history.
