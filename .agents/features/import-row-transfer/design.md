# Import Review: Mark a Row as a Transfer — Design

No migration.

## API

A row in `POST /transactions/bulk-create` may carry `transfer`, with the fields of
`POST /transactions/:id/convert-to-transfer`: `account_id`, and `counterpart_transaction_id`,
`counterpart_amount` or `exchange_rate`. Rows without it behave as before. The response counts
such rows in `transfers`. `created` counts rows, not the counterparts made for them.

## One set of transfer rules

Convert and import share both steps:

- `transfer_service::resolve_other_leg`: accounts, direction, amount and rate. Runs before the
  DB transaction and gives an `OtherLeg` (new or existing).
- `repositories::transfer::join_transfer_conn`: runs on the caller's DB transaction. Locks the
  transactions, checks an existing counterpart, inserts the new leg and the `transfers` row.
  The lock also stops two requests from taking the same counterpart.

## Failure

A transfer that can't be made stops the whole import with an error naming the row, and nothing
is written. The review stays open with every edit, so the user fixes that row and tries again.
A bank row that was imported in the meantime is skipped together with its transfer.

- Bank rows: `import_linked` joins the transfer in the savepoint that creates the transaction
  and its sync record.
- CSV rows: `create_rows_with_transfers`, one DB transaction. Without transfers the single
  multi-row insert is still used.

## Frontend

- `CounterpartFields`: account, suggestions, search, new counterpart. Taken out of
  `ConvertDialog`, which uses it too.
- `useImport` keeps a `TransferDraft` per row. Changing the amount or date drops the linked
  transaction, because the suggestions depend on them. Import waits until every ticked
  transfer has its other side.
- A transaction picked by one row is disabled in the others.
