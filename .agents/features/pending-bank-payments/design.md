# Pending bank payments: design

**Requirements**: [requirements.md](./requirements.md)
**GitHub Issue**: [#368](https://github.com/abhijeet-reddy/master-of-coin/issues/368)
**Date**: 2026-12-31

Nothing is stored. The bank is asked each time, so a payment that settles or disappears is gone on the next read.

## Does the bank's balance count pending payments?

TrueLayer documents `current` as without pending payments and `available` as with them, plus any overdraft. Banks don't all follow that, so `services/bank_comparison.rs` reads it off the figures, with P the sum of the pending payments:

| `available` - `current` (with or without the overdraft) | `current` |
| --- | --- |
| P | leaves pending payments out |
| 0 | counts them, because `available` always does |
| Anything else, both, or no `available` | not known |

Some banks leave them out of both balances, which looks like the second row. When the ledger agrees with that reading and not with "counts them", the answer is "not known" too.

## The comparison

The ledger may have some of the payments already (E) and lack the others (M).

- Counted: difference = `current` - ledger - M
- Left out: difference = `current` - ledger + E
- Not known: `UNCERTAIN`, with the plain difference and whether pending payments would explain all of it

A payment is in the ledger when it was imported while pending (`bank_sync_records`), or when `import_service::find_bank_matches` finds a transaction like it that is linked to no bank row. One transaction stands for one payment.

## API

`GET /bank-providers/:id/balance` also returns `pending` and `comparison`. The pending request runs beside the balance request, stops after 6 s, and never fails the balance: `pending.status` is `UNSUPPORTED` (TrueLayer 501) or `FAILED`, and the figures are null, not 0. An API key without Transactions: Read gets the count and total but no list.

Bank sync reports have `pending` on each row and in the summary, where `new_transactions` counts settled rows only, and `pending_status`. The bank has no date range for pending payments, so the sync applies its own.

## UI

- `BankDrift` is the bank side of the Drift panel. The wording is in `bankVerdict` (`accountsModel.ts`).
- A transaction write marks `keys.bankBalances` stale, because the server compares.
- In the import review a pending row has a badge and starts unticked (`defaultSelection`).
