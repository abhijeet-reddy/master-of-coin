# Bank Sync Lookback Range — Implementation

## Backend Implementation

- [x] `BankProviderError::{HistoryNotAvailable, InvalidDateRange}` + `is_date_range_error()`
- [x] `truelayer::classify_data_api_error` used by `authenticated_get`
- [x] `bank_sync_service::{fetch_transactions_error, job_error_message, validate_sync_range}`
- [x] Worker stores `job_error_message` on failed bank sync jobs
- [x] `start_sync` handler validates the range
- [x] `schedule_service::build_job_input` sends a rolling range for `BANK_SYNC`
- [x] Tests: `tests/integration/database/test_bank_sync_range.rs`

## Frontend Implementation

- [x] `lib/syncRange.ts`
- [x] `SyncRangeButton` on dashboard, account card, account page
- [x] Retry keeps the original span
- [x] Schedule form "How far back" for bank sync, shown in schedule details
- [x] Tests: `tests/unit/syncRange.test.ts`, `tests/unit/schedules.test.ts`

## Follow-ups

- [ ] Offer a longer backfill (beyond 90 days) right after connecting or reconnecting a bank,
      while the bank's longer consent window is open.
