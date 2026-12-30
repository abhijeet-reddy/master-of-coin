# Confirm external writes: design

## Protocol

The web app's HTTP client sends `X-External-Writes` on every request that is not a read.

| Value | What the server does |
| --- | --- |
| `ask` | Rehearses the request. Nothing to write elsewhere: runs it. Otherwise saves nothing and answers `428`. |
| `confirmed <token>,<token>` | Runs it. Only the writes with those tokens are sent. |
| (absent) | Runs it as always. |

```json
{
  "error": "This also changes something outside Master of Coin. Nothing was saved yet.",
  "confirm_with": "confirmed 42ce8f8238d67e4f",
  "writes": [
    {
      "action": "update",
      "summary": "Update “Dinner” on Splitwise",
      "transaction_id": "…",
      "expense_url": "https://www.splitwise.com/expenses/4776926480",
      "currency": "EUR",
      "changes": [{ "field": "total", "before": "30.00", "after": "45.00" }],
      "people": [{ "name": "Nikil", "owes_before": "10.00", "owes_after": "15.00", "change": "5.00" }]
    }
  ]
}
```

`confirm_with` is the header value that goes ahead. `action` is `create`, `update`, `delete`, `restore`, `create_group`, `connect`, `fetch` or `unknown`. A negative `owes_*` means the person is owed. When a write changes the expense's currency, `currency` is the new one, `currency_before` is the one the `before` amounts are in, and `change` is null.

## Backend

| Piece | Role |
| --- | --- |
| `middleware/external_writes.rs` | The protocol. Sits in `RouteTable` around every signed-in route, so a new route cannot miss it. Runs the request through `api_router` with a changed `AppState`. |
| `services/external_writes/rehearsal.rs` | Opens one connection in a transaction that is never committed, runs the request on it, then describes what was recorded. |
| `services/external_writes/recorder.rs` | A `SplitProvider` that passes reads through and records writes. |
| `services/external_writes/guard.rs` | A `SplitProvider` that refuses writes whose token was not confirmed. |

A token is a hash of everything the provider call sends. The recorder and the guard both compute it from the call, so equal tokens mean equal calls. Each token allows one write.

### Rules for new code

- **Write to a split provider only through `SplitSyncService`.** A test fails if another file calls a provider write.
- **A handler that writes to any other outside service** checks `state.external_writes.rehearsal()` first, records an `ExternalWrite` and returns. SplitPro's connect does this.
- **Don't take a second pooled connection while holding one.** A rehearsal has a single connection. If it happens, the list says something could not be previewed and an error is logged.

### Jobs

A job runs later, so the rehearsal looks for jobs the request queued. A bulk sync is run through the recorder item by item (20 s at most; the rest is listed as a number). Its tokens are saved in the job's `input.confirmed_writes`, and the worker applies the same guard. The split rows of a bank import are handled the same way (#367).

### When something was missed

The guard refuses the write, and the sync record becomes `failed` with the reason. If a rehearsal knows it did not see everything, it adds an `unknown` entry. Confirming that entry lifts the guard, so the user is never locked out of an action.

### Locks

A rehearsal takes no sync lock. It holds row locks that the sync it would wait for may need, so waiting could never end.

## Paid-by-others edits

`PUT /transactions/:id` accepts `expense_details`. With the separate `PUT /debt-transactions/:id/metadata` first, declining the confirmation would keep half of the edit.

## Frontend

| Piece | Role |
| --- | --- |
| `api/client.ts` | Sends `ask` on every write. On a 428 it waits for the answer, then resends the same request with `confirm_with`. |
| `api/externalWrites.ts` | Holds the lists waiting for an answer. Requests sent together share one dialog. |
| `app/ConfirmExternalWrites.tsx` | The dialog, mounted once. It shows the server's list and works nothing out. |
| `lib/toastFailure.ts` | An error toast that stays silent for a declined write. |

Features do nothing to take part. A declined write rejects with `ApiError.isDeclined`; a form that can write elsewhere stays open without an error. Never add a second HTTP client: a unit test fails if one appears.

## Database

No change.
