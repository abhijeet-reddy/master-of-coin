# Default accounts: design

**Requirements**: [requirements.md](./requirements.md)
**GitHub Issue**: [#42](https://github.com/abhijeet-reddy/master-of-coin/issues/42)
**Date**: 2026-12-30

## Database

`user_default_accounts (user_id, currency, account_id, created_at)`, primary key `(user_id, currency)`. The user and the account both cascade on delete. A table rather than JSONB: the database guarantees one default per currency and no id of a deleted account.

## API

`default_accounts` on `/preferences` maps a currency to an account id.

| Case | Behaviour |
| --- | --- |
| `PUT` with the field | Replaces the whole map, in one DB transaction with the other fields |
| `PUT` without it | The map stays as it is |
| Not the user's, debt, archived or another currency | 422, nothing saved |
| Archived or moved to another currency later | Ignored and left out of `GET`, back once usable again |
| API key without Accounts: Read | The field is left out of `GET` |

`repositories::user_preferences::default_accounts` is the only place that decides which defaults can be used.

## Pulls

`create_transaction_from_external_expense` asks `preferences_service::default_account_for` first, then falls back to the newest non-debt account of the currency.

## UI

- `DefaultAccountsPanel` has one picker per currency the user has accounts in, with its own save. "None" clears a default.
- `useTransactionForm` starts a new transaction on the default account. The page the form was opened from wins, and an account the picker doesn't offer is never used (#254).
