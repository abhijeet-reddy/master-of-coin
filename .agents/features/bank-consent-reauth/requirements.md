# Bank Consent Reauth — Requirements

## Summary

When a bank's consent lapses, bank sync failed with a raw provider dump
("Internal server error: ... HTTP 403 Forbidden: {"error":"access_denied", ... "U028" ...}")
that the user could not act on, scheduled syncs kept calling the bank, and nothing in
the app said "reconnect". Detect the refusal, flag the connection, pause scheduled syncs,
and offer a one-click reconnect that keeps the connection, its bank account and its
import history (#140). Builds on the #141 connection model: expired = `is_active = false`
with `disconnected_at` NULL; no new status column.

## User Stories

- As a user, when my bank stops accepting the connection, the failed sync tells me in
  plain words that the bank needs me to confirm access again.
- As a user, I see a banner with a Reconnect button on Accounts, on Settings > Integrations
  and on the failed sync, without being redirected while syncs run in the background.
- As a user, Reconnect takes me straight to my bank when it can, and afterwards syncing
  picks up where it left off with no duplicate accounts or transactions.

## Acceptance Criteria

- [x] `classify_data_api_error(403, access_denied …U028…)` gives `ReauthRequired`; matched
      on the error code, never on message text.
- [x] A refresh `400 invalid_grant` gives `ReauthRequired`.
- [x] `5xx` (e.g. `503 provider_error`) is transient (`ProviderUnavailable`, retried with the
      existing backoff); `429` stays `RateLimited`.
- [x] A refused sync fails with "Bank sync failed: Your bank needs you to confirm access
      again. Reconnect the bank to keep syncing." No raw JSON or "Internal server error";
      the raw body is logged on the server only.
- [x] The connection is flagged (`is_active = false`, `disconnected_at` NULL, credentials
      and linked bank account kept).
- [x] Due scheduled bank syncs for a flagged (or disconnected) connection are skipped
      without a job; they resume once it is active again.
- [x] The banner and Reconnect button appear; a failed sync offers "Reconnect bank"
      instead of "Sync again".
- [x] Reconnect uses TrueLayer's `POST /v1/reauthuri` with the stored refresh token and
      falls back to the first-time connect flow when that is refused.
- [x] After reconnecting an expired connection: same connection row, the previous bank
      account is linked again if the bank still lists it, a catch-up sync from 3 days before
      the last sync is queued, the app opens it, and already imported rows stay imported.

### Warn before expiry (#169)

- [x] The consent expiry is stored on the connection, refreshed on connect and on each
      successful sync, and shown on the account and in Settings > Integrations.
- [x] "Reconnect before <date>" appears in the last 7 days only.
- [x] Reconnecting early keeps the connection, its bank account and history, and moves the
      expiry date.

## Scope

### In Scope

- Error classification, the flag, the scheduled-sync skip, plain job errors.
- Reauth link with fallback; relink + catch-up sync after an expired connection.
- Banner (Accounts, Settings > Integrations), Reconnect on the failed sync job.

### Out of Scope

- Reconnect after a user-initiated disconnect keeps the #141 behaviour (pick the bank
  account again, no automatic sync).
