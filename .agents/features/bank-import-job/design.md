# Bank import as a background job — Design

**Requirements**: [requirements.md](./requirements.md)
**GitHub Issue**: [#57](https://github.com/abhijeet-reddy/master-of-coin/issues/57)

## API

| Route | Permission | What it does |
| --- | --- | --- |
| `POST /bank-providers/sync/:job_id/imports` | Transactions write | Checks the reviewed rows and queues the job. `202 { job_id, status, total_items }` |
| `POST /bank-providers/imports/:job_id/retry` | Transactions write | Queues a new job with the rows that did not go through |

```json
{
  "transactions": [
    { "external_transaction_id": "tx-1", "title": "Netflix", "amount": -9.99, "date": "2026-12-10T00:00:00Z" }
  ],
  "links": [{ "external_transaction_id": "tx-2", "transaction_id": "…" }]
}
```

A row also takes `category_id`, `notes`, `transfer`, `splits` and `split_group_id` (as in
`bulk-create`; for splits see [import-row-split](../import-row-split/design.md)). The account and the
connection come from the sync job. Every bank transaction must be part of that sync.

Progress and result are read from `GET /jobs/:id`:

```json
{
  "summary": { "total": 2, "processed": 2, "created": 1, "transfers": 0, "linked": 1, "skipped": 0, "failed": 0 },
  "items": [
    { "external_transaction_id": "tx-1", "status": "created", "title": "Netflix", "amount": "-9.99", "date": "…", "transaction_id": "…" }
  ]
}
```

`status` is `created`, `linked`, `skipped` (already imported) or `failed` (with `error`).

## Database

`BANK_IMPORT` is added to the `job_type` enum. The rows to import are the job's `input` and the
outcomes its `result`.

## Rules

- **`import_linked` stays the only writer.** It takes the connection's lock and skips rows that are
  already imported, so running a row twice is safe. Everything else here relies on that.
- **The same checks run twice.** `transaction_service::check_bank_rows` runs when the import is
  queued, so mistakes are answered in the review, and again in the worker, because a category or an
  account can be deleted in between.
- **Rows go in batches of 50**, each in its own database transaction. `result` is saved after each
  one. It holds a partial report while the job runs and after it failed, so check the job's status
  before calling it final.
- **Retry leaves out rows that were created, linked or skipped.** It works on completed and failed
  imports.
- **The worker checks for a queued import or bulk sync every 2 seconds** while it waits for the
  next poll (`wait_for_next_poll`). Other job types keep `WORKER_POLL_INTERVAL_SECS`.

## Web app

| Piece | Role |
| --- | --- |
| `lib/bankImportJobs.ts` | Remembers the imports this session started and reads one until it is finished |
| `app/BankImportWatcher.tsx` | Mounted once. When an import finishes it refreshes what an import changes and shows a message, on any page |
| `useImport` | One hook for both imports. With a `syncJobId` it queues a job and follows it; without one it uses `bulk-create` |
| `BankImportPanel` | The result on the job page, failed rows first |

- A bank row's `temp_id` in the review is the bank's id for it, so an edited row keeps its bank link.
- Code that queues an import must call `trackBankImport`. Otherwise the ledger stays stale until
  the next reload.

`POST /transactions/bulk-create` and `POST /bank-providers/sync/:job_id/import` are unchanged, for
CSV imports and API keys.
