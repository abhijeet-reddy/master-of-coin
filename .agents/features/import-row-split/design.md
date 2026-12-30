# Import Review: Split a Row with People: Design

No migration.

## API

A row of `POST /transactions/bulk-create` and of `POST /bank-providers/sync/:job_id/imports` may
carry `splits` (`[{ person_id, amount }]`, amounts without a sign) and `split_group_id`, as on
`POST /transactions`. `transfer` and `splits` on one row is a 422.

- `bulk-create` answers with `split_sync_job_id` when it queued a job to send the splits.
- An item of a `BANK_IMPORT` result has `sync_error` when the row was imported but its split did
  not reach the provider. The row still counts as created.

## One set of split rules

`transaction_rules::SplitPlan` holds the checked split of one new transaction: `check` runs the
ownership and membership rules, `write` stores the signed shares. Creating a transaction,
`bulk-create` and the bank import all go through it, so rounding, signs and limits can't differ.

In the web app `forms/splitForm.ts` has the fields and rules, used by the transaction form and by
the review. `lib/importSplits.ts` adds only what the review needs: shares that follow the amount,
and totals.

## Provider entries

The confirmation of #114 applies to the whole import: one list, before anything is saved.

- **File import**: the splits are sent by a `BULK_SYNC` job, because each takes several provider
  calls. The job carries the confirmed tokens.
- **Bank import**: the import job sends each split after its row is saved. The rehearsal runs the
  split rows one at a time. If a row fails there, the rest is listed as a number.
- **An entry like it already exists with other shares**: it is left alone and reported. A plain
  bulk push would overwrite it, so the job is queued with `keep_mismatches`, and a retry keeps it.
- Rows with nobody linked to a provider queue and ask nothing.

## Failure

- A mistake the user can fix stops the import with the row's name and saves nothing. The review
  stays open with every split.
- In a bank import, a row that fails in the worker is reported and the others go on. Its split is
  part of the job's input, so a retry still has it.
- A split that can't be sent never undoes the import.

## Frontend

| Piece | Role |
| --- | --- |
| `useImport` | A `SplitDraft` per row. Marking a row as a split drops its transfer, and the other way round |
| `SplitToggle`, `SplitPicker` | The mark on a row, and the line under it that says who owes what. One editor is open at a time |
| `BulkSplit` | Splits every ticked row that is not a transfer |
| `SplitFields` | The form's own fields. The `row` prop gives the "paid back" words and the row's share mode |

Equal shares leave a part for the user when money went out. When money came in, all of it is
shared among the people picked, because it came from them.
