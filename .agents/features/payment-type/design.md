# Payment Type: Design

**Requirements**: [requirements.md](./requirements.md)
**GitHub Issue**: [#364](https://github.com/abhijeet-reddy/master-of-coin/issues/364)
**Date**: 2026-12-31

## 1. Overview

A payment is an ordinary transaction whose splits add up to its whole amount, plus one row that says it is a payment and who sent or received the money. Balances and provider sync keep reading the splits.

## 2. What the user sees

- **Type** is Expense, Income or Payment. With Payment, "Who paid?" offers They paid me and I paid them.
- **One person.** Picking the sender settles their own balance with the whole payment. The balance before and after is shown.
- **Someone else, or several.** The same section becomes a list of people and amounts, each with its balance before and after, and a bar with what is left to assign. The sender doesn't have to be on it.
- **Suggestions.** An empty amount is filled with what the person owes in the account's currency. In the list, each person gets what they owe or what is left, whichever is smaller. A filled amount is never replaced.
- **Balances** are in the account's currency only. When editing, "before" leaves this payment out.
- **No category** is asked for or shown, and a payment is never marked as uncategorised.
- **Unlinked people** are named, with a Connect button.
- **Splitwise and SplitPro** ask the same question as for any split (#365).
- **Mark as payment** is next to Convert to transfer, in the row menu and the drawer. Like that, it is not offered for a transaction divided between categories. Account, amount and date stay. A person whose name is in the title is offered as a button and never filled in.
- Changing Type on an edit turns a payment back into an expense or income.

## 3. Database

`payments`:

| Column | Type | Notes |
| --- | --- | --- |
| `transaction_id` | UUID, primary key | references `transactions`, ON DELETE CASCADE |
| `person_id` | UUID, null | who sent or received it; references `people`, ON DELETE RESTRICT like `payer_person_id`. Null means not recorded |

The migration adds a row, with `person_id` null, for every transaction that is money in on an own account, is not a transfer, and has splits adding up to its whole amount. None of that money was the user's income. Deleted transactions are included, so restoring one gives a payment. Expenses split in full are not touched, because they may be purchases made for someone. Amounts, splits, categories and sync records are not changed.

## 4. API

- `payment: { person_id } | null` on create and update requests and on every transaction response. On an update a missing field leaves it alone and `null` makes it an ordinary transaction again.
- Rules, in `transaction_rules.rs` for both write paths: the splits add up to the amount exactly; the person belongs to the user; not on a debt account, not a transfer, not divided into category parts. Judged on what the transaction ends up with, so an edit of the amount alone is refused when it breaks the total.
- A stored category is kept but not returned to the ledger as missing, so undoing "Mark as payment" loses nothing.
- No new endpoint for the balance before and after. The form takes each person's `debts` from `GET /people`, which the server works out, and adds or subtracts only this payment.
- `POST /split-matches` takes `is_payment`, so the preview compares the amount a payment would send.
- Imports: money in that is split in full becomes a payment, the same rule as the migration.

## 5. Income, spending and budgets

Every query in `repositories/analytics.rs` that adds up income or spending, and `calculate_spending_by_currency`, leaves out transactions with a `payments` row, whatever their category. Account balances and the ledger's day totals still count them, as they do transfers.

## 6. Provider sync

Money in already sends only the linked people's parts (#363). A payment the user made does the same: its cost is the total of the linked people's splits, so an unlinked person no longer blocks it. The rule stays in `LocalExpense` in `split_comparison.rs`, so sync, drift check and pull agree. An ordinary expense still refuses (#106).

## 7. Testing

- Server: each acceptance item above; both write paths for every rule; both directions; two currencies; trash and restore; the migration on money in split in full, split in part, transfers and full expenses; every income, spending and budget query.
- Providers: one push with the right shares in both directions, with and without an unlinked person; edit, delete and restore.
- Web: form rules, suggestions, the title suggestion that is never filled in, and switching Type.
- Playwright: record, divide, mark an existing row, edit, delete and restore, at phone and desktop widths.

## 8. Delivery

1. Server: table, migration, API, reports and provider sync.
2. Web app: form, Mark as payment, ledger and details.
