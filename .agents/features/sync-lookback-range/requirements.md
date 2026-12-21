# Bank Sync Lookback Range — Requirements

## Summary

Let the user choose how far back a bank sync reaches (last 30, 60 or 90 days) from the UI.
The backend already honoured `from_date`/`to_date` on `POST /bank-providers/:id/sync`, but
every frontend call site sent `{}`, so syncs were always the 30-day default (#132).

## User Stories

- As a user, I can sync a bank account for the last 30, 60 or 90 days, so I can backfill
  transactions the default 30-day window missed.
- As a user, a scheduled bank sync covers the window I chose for it.
- As a user, if the bank refuses the range, I see why instead of a silent partial import.

## Acceptance Criteria

- [x] Every manual bank sync action (dashboard, account card, account page) syncs the last
      30 days in one click and offers 30 / 60 / 90 days from a menu beside it.
- [x] Every sync request sends both `from_date` and `to_date` (with only one end, TrueLayer
      picks its own default window).
- [x] Retrying a bank sync job reaches back as far as the original job did, ending now.
- [x] Scheduled bank syncs take a "How far back" setting (`lookback_days`, default 30) and
      each run sends an explicit rolling range.
- [x] TrueLayer `403 sca_exceeded` and `400 invalid_date_range` fail the job with a readable
      reason. The range is never shortened silently.
- [x] A range that ends before it starts is rejected with 400.

## Scope

- Frontend: shared range helper, split sync button, schedule form field, retry.
- Backend: error classification, readable job error, range validation, schedule input.

## Out of Scope

- Backfill beyond 90 days right after (re)connecting a bank, while the bank's longer
  consent window is open. Follow-up.
- Free-form date pickers for a sync.

## Dependencies

- TrueLayer Data API error codes: docs.truelayer.com/docs/data-api-errors.

## Open Questions

- Some banks may treat a from date of exactly 90 days ago as "older than 90 days". If so the
  90-day option fails with the readable `sca_exceeded` message, and the preset can drop to 89.
