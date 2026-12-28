# Bank Consent Reauth — Implementation

## Backend Implementation

- [x] `BankProviderError::{ReauthRequired, ProviderUnavailable}`, `is_reauth_required()`,
      `ProviderUnavailable` retryable
- [x] `truelayer::{classify_data_api_error, classify_token_refresh_error}`
- [x] `BankProvider::generate_reauth_url` (default + TrueLayer `/v1/reauthuri`)
- [x] `bank_sync_service`: `auth_url_for`, `complete_oauth_callback`, `needs_reauth`,
      `mark_reauth_required`, plain `fetch_transactions_error`
- [x] Handlers: async auth-url, callback redirect carries `bank_sync_job`
- [x] `schedule_service::should_skip_run` + `ScheduleRepository::skip_run`, used by the worker
- [x] Tests: `tests/integration/database/test_bank_reauth.rs` (12), updated
      `test_bank_sync_range.rs` and `test_bank_reconnect.rs`

## Frontend Implementation

- [x] `accountsNeedingReauth`, `ReconnectBanner` (Accounts, Settings > Integrations)
- [x] Failed bank sync job: "Reconnect bank" instead of "Sync again"
- [x] `bank_sync_job` return: toast + open the catch-up sync
- [x] Tests: `tests/unit/accounts.test.ts`

## Follow-up

- [x] Warn ahead of expiry from `/data/v1/me` (#169): `consent_expires_at` column,
      `BankProvider::fetch_consent_expiry`, `reconnect_due`, early reauth, second banner
