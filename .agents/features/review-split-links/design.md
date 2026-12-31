# Review Split Links Before Saving: Design

**Status**: Approved by the owner on 2026-12-31

## Matching

One module, `services/split_matching.rs`, replaces both searches in `SplitSyncService`
(`find_split_match_on_provider`, `find_debt_split_match`). It compares `LocalExpense`
(`split_comparison.rs`) with the provider's expenses, so "exact" means exactly what the sync and the
drift check call equal.

| | Rule |
| --- | --- |
| Suggested | At least one of the same people, within 7 days, and a cost within 5% or 2.00, whichever is more |
| Exact | `LocalExpense::agrees_with`, and within 3 days (today's window) |
| Pre-selected | The only exact match, unless another row of the request matches the same expense exactly. With nothing found, a new entry |
| Order | Exact, same people and direction, amount difference, days apart, title |
| Left out | Expenses linked to another transaction, and deleted ones |
| Other currency | Compared at today's rate, shown in its own currency with "In GBP", never exact. No rate: counted in `not_compared`, and then nothing is pre-selected |

The server sends the order and the reasons. The web app works nothing out (principle 4).

## API

### Preview

`POST /split-matches` (reads only; Transactions:read and People:read). Takes up to 1000 rows, each
with a caller's `key`, the fields of the transaction to be saved, and `transaction_id` when it exists.

```json
{
  "rows": [{
    "key": "r1",
    "providers": [{
      "provider_type": "splitwise",
      "status": "checked",
      "seen": "9f2c…",
      "preselected": null,
      "not_compared": 0,
      "suggestions": [{
        "expense_id": "4848769768", "title": "Payment", "date": "2026-12-23",
        "cost": "49.97", "currency": "EUR", "expense_url": "…", "exact": false,
        "reasons": [{ "kind": "amount", "difference": "-0.03" }, { "kind": "date", "days": -1 }],
        "people": [{ "name": "Arya", "paid": "49.97", "owed": "0.00" }]
      }]
    }],
    "not_connected": ["<person id>"]
  }]
}
```

- `status` is `checked`, `unreachable`, `linked` (the transaction has its expense already) or
  `blocked` (somebody on an expense is on no provider, which the sync refuses, #106). Unreachable is
  never an empty list.
- `preselected` is `{"action": "link", "expense_id": "…"}`, `{"action": "create"}` or `null`.
- Something someone else paid is sent as `paid_by_other` instead of `account_id` and `splits`.
- The other reasons are `currency` (with `converted`), `direction`, `people` and `shares`.
- `seen` is a hash of the row's figures and of every suggestion with its content. The title is left
  out, because it only changes the order.
- Rows are grouped by provider and friend, and each group reads the provider once for the whole date
  range, following `next_offset`. The answer is kept for 60 s per user, so typing doesn't ask the
  provider again. A save never uses the kept answer.

### Stating a choice

`split_links` on `POST` and `PUT /transactions`, `POST /debt-transactions`, and on each row of
`bulk-create` and the bank import:

```json
"split_links": [
  { "provider_type": "splitwise", "action": "link", "expense_id": "4848769768", "seen": "9f2c…" },
  { "provider_type": "splitpro", "action": "create", "seen": "77ab…" }
]
```

`action` is `link`, `create`, `local` or `review` (ask me later). `seen` is optional: a script that states its choice without
it gets that choice, provided a `link` still names a free expense.

### Checking again at submit

The save repeats the search. If `seen` no longer fits, nothing is saved and the answer is the `428` of
#114 with `links` instead of `writes`: for each choice why it no longer holds (`gone` when the chosen
expense is, else `changed`) and the fresh preview, whose `seen` the next request states. A provider
that can't be read at this point turns the choice into `review`, and the save goes on.

The answer to a save has `split_links` too: `synced`, `local` or `waiting` for each choice.

A `create` whose choice came with a fitting `seen` counts as confirmed, so it is left out of the list.
**The form is the confirmation, and the #114 dialog opens only for something the form did not show.**
A link writes nothing to the provider.

## What every route does without a stated choice

| Route | Today | After |
| --- | --- | --- |
| Create, edit of an unlinked transaction, debt, bulk-create, bank import | Links or creates | MOC only, Links to review |
| Edit of a linked transaction | Pushes | The same |
| Sync button, bulk push of an unlinked transaction | Links or creates | The web app opens the choices; a client without one gets Links to review |
| Retry of a failed sync | Search, link or create | Repeats the stored choice if `seen` still fits, else Links to review |
| Restore from Trash | Undeletes, or creates again | Undeletes; if that is impossible, Links to review |
| `skip_split_sync` | Not sent | The same as `local`: not sent, not listed |

**API clients that rely on automatic sync** keep saving without a change, but nothing is sent until
they add `split_links` or the user answers in the list. This goes at the top of the release notes with
an example request.

## Database

One migration, additive. Existing links and records are not touched, and no existing transaction is
added to the list.

- `split_link_reviews`: `transaction_id`, `split_provider_id`, `user_id`, `reason` (`not_asked`,
  `unreachable`, `link_failed`, `changed`), `detail`, `choice` (the stated one, for a retry),
  `attempted`, `created_at`. Unique per transaction and provider; cascades with the transaction. A
  row is deleted when it is answered.
- An accepted difference is a row of `ignored_drift_items` (#41): it already means "leave this until an
  amount or a share changes on either side", and it can be undone under Ignored in the drift report.

## Accepted differences

- The sync treats a linked pair as equal while both sides still say what was accepted, and the drift
  check lists it under Ignored. When either changes, it is reported as before.
- An edit that changes no figures (title, date, notes) pushes only those fields. An edit that changes
  the amount or a share pushes everything, and the confirmation shows
  the old and new amounts.

## Links to review

`GET /split-links` (asks no provider, so the alert uses it too), `GET /split-links/matches` and
`POST /split-links/resolve` (many choices, answered row by row). Suggestions are looked up when the
page opens, never stored, so they can't be old.

- `/transactions/links`, reached from the Transactions page and from an alert in the status strip
  while anything waits.
- One save for every picked row. A row that fails stays, with the reason.

## Saving, then linking

The transaction, its choice and a `split_link_reviews` row are written in one database transaction.
The provider part runs after it, inside the sync's transaction lock, and removes the review row when
done. A crash or a failure in between leaves the row in the list, never a silent gap. A resend with the
same `Idempotency-Key` returns the first transaction and starts nothing, and a create whose answer was
lost is traced as today (#240), so a retry can't make a second expense.

## Frontend

| Piece | Role |
| --- | --- |
| `components/links/LinkChoices` | The options of one provider. Used by the form, the import, the list and the #114 dialog |
| `hooks/useFormLinks` | The preview, 500 ms after the last change. A choice belongs to the `seen` it was made for, so editing people, amount or date drops it |
| `SaveSummary` | The line beside Save. It says what saving does outside MOC and goes to the choices |
| `ImportDialog` | The question sits under the row's split, folded to one line once chosen. "Go to the next one" finds what is left |

The #183 question ("You may already have this") stays with the row. This one sits inside the split and
always names the provider.

## Principles

Principle 1 ("always in sync") needs a sentence: a split the user keeps in MOC only, or hasn't answered
yet, is not out of sync. The wording goes into `PRINCIPLES.md` with the owner's approval as its quote.
