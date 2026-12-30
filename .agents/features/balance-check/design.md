# Balance check: design

**Requirements**: [requirements.md](./requirements.md)

Every amount is signed like a person's balance: positive means they owe the user. `difference` is
always the balance here minus the provider's.

## API

| Endpoint                        | API key permission             | Answer                                        |
| ------------------------------- | ------------------------------ | --------------------------------------------- |
| `GET /people/balance-checks`    | People read                    | Everyone linked, balances only                |
| `GET /people/:id/balance-check` | People read, Transactions read | One person, with the reasons for a difference |

A provider that can't answer is not an error. The answer is 200 with `matches: null`, the reason in
`unavailable`, and no provider balance. If only the expenses can't be read, the balances are kept and
`reasons_unavailable` says why.

## Reading the provider

Three reads on the `SplitProvider` trait: `get_friend_balances`, `get_shared_expenses` and
`get_shared_expense`.

- **A friend without a balance is left out of the answer**, so it can't be read as 0. On Splitwise,
  someone missing from `get_friends` is asked for with `get_friend/:id`. SplitPro answers with an empty
  list both for "settled" and for an unknown id, so only someone on its friends list counts as settled.
- **What an expense changes between two people** is worked out in `split_provider/balances.rs`. With one
  payer, everyone owes that person their share, so an expense a third person paid changes nothing. With
  several payers, Splitwise's own `repayments` decide.
- Splitwise expenses are read until a page brings nothing new, because it may send fewer than asked for.

## Reasons (`balance_check_service.rs`)

| Kind               | Cause                                                            |
| ------------------ | ---------------------------------------------------------------- |
| `only_here`        | `sync_skipped`, `sync_failed`, `expense_deleted` or `not_synced` |
| `only_on_provider` | none, or `not_removed`: deleted or un-split here, still there    |
| `amounts_differ`   | none, `not_split_with_them` or `different_currency`              |

A linked expense missing from the friend's list is looked up by its id before it counts as deleted.

What the reasons don't add up to is `unexplained`. Splitwise and SplitPro can simplify the debts in a
group, which moves a debt from one person to another with no expense behind it.

## UI

The person page has a Balance check panel, for linked people only. Splits skipped on purpose have their
own list, without a warning colour. The people list has one line per linked person. Both are kept for
five minutes and read again after a transaction write.
