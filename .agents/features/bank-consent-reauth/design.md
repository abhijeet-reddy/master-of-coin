# Bank Consent Reauth — Design

## Errors (`services/bank_provider`)

- `BankProviderError::ReauthRequired`: the bank no longer accepts the consent. Not retryable.
  `is_reauth_required()`.
- `BankProviderError::ProviderUnavailable`: 5xx from the bank/provider. Retryable.
- `truelayer::classify_data_api_error`: `403 access_denied` → `ReauthRequired`,
  `5xx` → `ProviderUnavailable`. Logs the raw body (warn) for those two.
- `truelayer::classify_token_refresh_error`: `400 invalid_grant` → `ReauthRequired`; other
  400/401 → `TokenExpired` (as before); 5xx → `ProviderUnavailable`.

## State

No migration. Expired = `is_active = false`, `disconnected_at` NULL (#141). The flag is set
through the version-checked `repositories::bank_provider::deactivate`, so a reconnect that
lands mid-sync is never overwritten (`mark_reauth_required` returns the connection-changed
error then).

Set from: refresh refused (`TokenExpired | ReauthRequired`), no refresh token, a fetch of
transactions or balance answering `ReauthRequired`.

## Job errors

`fetch_transactions_error` returns `BadRequest(<plain text>)` for date-range, reauth and
provider-unavailable errors, so `job_error_message` stores "Bank sync failed: <text>".

## Scheduled syncs

`schedule_service::should_skip_run(pool, schedule)`: true for a `BANK_SYNC` schedule whose
`bank_provider_id` names the user's connection and it is not active. The worker then calls
`ScheduleRepository::skip_run` (moves `next_run_at`, no job, `last_run_at` untouched).
Manual "Run now" is unchanged.

## Reconnect

- `BankProvider::generate_reauth_url(refresh_token, state, redirect_uri)`: trait default
  errors; TrueLayer POSTs `/v1/reauthuri` (`response_type=code`, same `redirect_uri`, our
  signed `state`) and returns `result`.
- `bank_sync_service::auth_url_for(pool, provider, user, account, redirect_uri)`: for an
  expired connection with a stored refresh token, tries the reauth link, else falls back to
  `generate_auth_url`. `GET /bank-providers/truelayer/auth-url` uses it, so every Reconnect
  button gets it.
- `bank_sync_service::complete_oauth_callback(...)` (callback): exchange + `store_connection`
  as before (row reused, `external_account_id` cleared). If the row was expired and had a
  linked bank account that `fetch_accounts` still returns, relink it and queue a `BANK_SYNC`
  job from `last_sync_at - 3 days` (overlap for late-booked rows; dedupe flags them). Returns
  the job id; the callback redirects to `/settings?bank_connected=true&bank_sync_job=<id>`.

## Frontend

- `accountsModel.accountsNeedingReauth(banks, accounts)` (expired, not archived).
- `ReconnectBanner` (Accounts page, Settings > Integrations): warn-tinted banner, one
  Reconnect per account, `useConnectBank`. Enters with `moc-drop`; the global `rm` class
  shortens it under reduced motion.
- `JobDetailPage`: a failed bank sync whose connection is expired shows "Reconnect bank"
  and hides "Sync again".
- `bankConnect.readBankReturn` reads `bank_sync_job`; `useBankConnectReturn` toasts
  "Bank reconnected" and opens `/jobs/bank-sync/<id>`.

## Warn before expiry (#169)

- `bank_providers.consent_expires_at` (nullable): TrueLayer `GET /data/v1/me`
  `results[0].consent_expires_at`, read by `BankProvider::fetch_consent_expiry` (trait
  default: no date) in the OAuth callback and after each successful sync.
- Best effort: a failed read (10 s limit) is logged and keeps the stored date; it never fails
  the connect or sync. Writes are conditional on `credentials_version`. `reconnect` and
  `disconnect` clear the date, since the old consent is gone.
- `BankProviderRecord::reconnect_due`: active and within `RECONNECT_WARNING_DAYS` (7) of the
  expiry, or just past it. It is the only place the window is defined: the API returns it and
  `auth_url_for` / `complete_oauth_callback` use it, so whenever the app offers an early
  reconnect the server renews the consent and relinks the bank account.
- Frontend: `accountsDueReconnect` feeds a second prompt in `ReconnectBanner`; the account's
  Provider panel shows "Access until" and, when due, a notice with Reconnect. Syncing stays
  available until the bank refuses.
