# Ignore drift items: design

**Requirements**: [requirements.md](./requirements.md)

## Data

`ignored_drift_items` holds one row per item and user.

| Item                | `transaction_id` | `provider_type`, `external_expense_id` |
| ------------------- | ---------------- | -------------------------------------- |
| Drifted             | set              | set                                    |
| Missing on provider | set              | null                                   |
| Missing locally     | null             | set                                    |

`difference` is the amounts and shares that were ignored, as text. Numbers are written with two
decimals and shares are sorted, so only a real change alters it. Titles and dates are not in it.

A transaction split across providers can be missing on one of them. That item also has a
`provider_type`, with no expense id.

A row goes when its transaction is deleted for good.

## Reports are not rewritten

`background_jobs.result` stays as the worker wrote it. `drift_ignore_service::mark_ignored` applies the
ignored items each time a job is read: it sets `ignored` on the items, takes them out of `drifted` and
`missing_*` in the summary, and counts them under `ignored`. The totals still include them.

Every endpoint that returns a drift job must go through `mark_ignored`: `/jobs`, `/jobs/:id`,
`/schedules/:id` and `/drift-detection/:job_id`.

## API

`PUT /drift-detection/:job_id/ignored` with `{ignored, items}`, Transactions write. An item is named by
`transaction_id`, or by `external_expense_id` and `provider_type` when it is missing locally. When the
transaction has an item on each of its providers, `provider_type` is needed with the transaction. The server
finds it in that job's report and works out the difference. One unknown item refuses them all (422).

## UI

The drift report has a checkbox on each row, "Select all" and one button per tab, and an Ignored tab.
The toast offers Undo. The sync wizard gets `openReport(report)`, which has no ignored items.
