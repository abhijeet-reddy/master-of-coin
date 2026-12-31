# Units and market price: Requirements

**GitHub Issue**: [#379](https://github.com/abhijeet-reddy/master-of-coin/issues/379)
**Date**: 2026-12-31
**Status**: Approved with changes on 31 Dec 2026 (design.md, section 0)

## Summary

An investment account can hold units (shares, funds, coins) priced from the market, plus
cash. Its value follows the price without manual updates. A vesting schedule lists units
that arrive later and asks how many were received on each date.

## Acceptance criteria

Those of the issue, split over two pull requests.

**PR 1, units and price**

- [x] 10 units at 50.00 and 25.00 cash show 525.00 and follow the price.
- [x] A price in another currency is converted correctly.
- [x] A failed or old price keeps the last value and is marked as old. Never 0.
- [x] Price moves don't appear as transactions, income or spending.
- [x] Synced and hand-entered accounts work as before.
- [x] Switching the method keeps the history from before the switch.
- [x] US stocks can be added and priced.
- [x] The account form offers "Sync from a provider" with a provider picker, and connecting
      Trading 212 through it works as before.

**PR 2, vesting schedule**

- [x] Unvested units are visible and excluded from the balance and net worth.
- [x] On a vest date the user is notified, and the warning stays until it is answered.
- [x] Confirming 11 of 20 adds 11, takes 20 off unvested, and can't be applied twice.
- [x] Confirming with cash now 40.00 (it was 25.00) sets cash to 40.00, not 65.00, and is not
      income. Submitting twice changes nothing more.
- [x] "Not yet" asks again on the chosen day. "Didn't vest" only removes the units.

## Out of scope

- Messages outside the app (email, push).
- Profit and loss, cost basis, dividends and tax.
- Automatic stock splits. The user corrects the units.
- Syncing a Trading 212 crypto account (#366). Units x price is a way to track one by hand.
