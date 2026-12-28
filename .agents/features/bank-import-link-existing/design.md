# Bank Import: Link to an Existing Transaction — Design

No migration: a link is a `bank_sync_records` row like any other import.

## Matching

`import_service::compare_existing` is the one duplicate rule: exact amount, same account, days
apart within a window. CSV (`check_duplicates`) keeps its window of 1 day and its threshold.
`find_bank_matches` uses 5 days and returns every candidate, closest first. A same-day match is
`HIGH`/`MEDIUM`, a nearby day is `LOW` ("Weaker match" in the UI). Transactions already linked
to a bank row, of any connection, are left out.

`GET /bank-providers/sync/:job_id/matches` (Transactions read) runs it for the job's rows that
are not imported yet. The import status and the candidates are both read live, not from the
saved job result.

## Linking

`POST /transactions/bulk-create` takes
`bank_sync_metadata.links: [{ external_transaction_id, transaction_id }]` next to the rows to
create, and answers with `linked` and `link_errors: [{ external_transaction_id, error }]`.

`repositories::bank_sync::import_linked` handles both in its one DB transaction. It locks the
connection, then the target transactions in id order, and checks each link again: same user,
same account as the connection, not in the trash, not linked to another bank row, and the bank
row not imported already. A link that fails a check is refused with a reason and the other rows
go on; a database error still rolls everything back.

If the bank row was imported before and that copy is in the trash, the link moves and the trashed
copy is recorded in `bank_sync_superseded_links`, so restoring it is refused (#58).

## Frontend

- `BankReportPanel` fetches the matches each time the review opens. If that fails the review
  does not open, because importing without the check is what makes duplicates.
- `importModel`: `RowChoice` (link, new, skip) per row in `useImport` state. `selected` holds only
  rows that will be created, so totals and bulk category ignore linked rows.
- `MatchPicker`: one radio group per matched row: each candidate, Import as new, Skip. A candidate
  another row already took is disabled. "Select all" does not touch matched rows.
