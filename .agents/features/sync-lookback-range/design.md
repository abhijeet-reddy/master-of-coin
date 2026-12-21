# Bank Sync Lookback Range — Design

## 1. Overview

Wire the existing `BankSyncRequest { from_date, to_date }` to the UI, make scheduled bank
syncs send a rolling range, and turn provider date-range refusals into readable job errors.

## 2. Architecture

### 2.1 Range helper (`frontend/src/lib/syncRange.ts`)

- `SYNC_RANGE_DAYS = [30, 60, 90]`, `DEFAULT_SYNC_RANGE = 30`: the one place to change presets.
- `syncRange(days, now)` returns `{ from_date, to_date }`, both always set.
- `syncRangeDaysOf(jobInput)` gives a past job's span, so a retry matches it.

### 2.2 Split sync button (`SyncRangeButton`)

Main button syncs the default 30 days (unchanged one-click behaviour). A chevron opens the
existing `Menu` with "How far back": Last 30 / 60 / 90 days. Used on the dashboard provider
list, the account card footer and the account page Provider panel. The account card's
overflow-menu item keeps the one-click default.

### 2.3 Provider errors

`truelayer::classify_data_api_error(status, body)` maps failed Data API responses:

| Response                    | Error                                   |
| --------------------------- | --------------------------------------- |
| 403 `sca_exceeded`          | `BankProviderError::HistoryNotAvailable` |
| 400 `invalid_date_range`    | `BankProviderError::InvalidDateRange`   |
| 401 / 429 / other           | unchanged mapping                        |

Both new variants are non-retryable. `bank_sync_service::fetch_transactions_error` turns them
into `ApiError::BadRequest(<readable message>)`; the job fails and nothing is imported.
`job_error_message` stores "Bank sync failed: <message>" without the "Bad request:" prefix.

## 3. Database Changes

None. Schedules store `lookback_days` in the existing `parameters` JSON.

## 4. API Changes

### 4.2 Modified Endpoints

- `POST /bank-providers/:id/sync`: 400 when `from_date >= to_date`.
- Scheduled `BANK_SYNC` job input gains `from_date = now - lookback_days` (default 30) and
  `to_date = now`.

## 5. Frontend Changes

- New: `lib/syncRange.ts`, `features/accounts/components/SyncRangeButton.tsx`.
- Modified: `useSyncProvider`, `useSyncBank`, `useAccountSync`, `useRetryJob`, schedule form
  ("How far back" select for bank sync), `parameterLines`.

## 6. Error Handling

No silent clamp. A refused range fails the job with the bank's reason in plain words.

## 7. Testing Strategy

- Backend (`integration_database::test_bank_sync_range`): mocked TrueLayer error bodies,
  job error text, range validation, schedule input.
- Frontend unit: `syncRange.test.ts`, updated `schedules.test.ts`.
- Local stack with a fake TrueLayer (TLS, network aliases) to assert the from/to the worker
  sends and the job error shown in the UI.

`fetch_transactions` makes a single request: TrueLayer's Data API v1 transactions endpoint
returns all results for the range in one `results` array, with no pagination.
