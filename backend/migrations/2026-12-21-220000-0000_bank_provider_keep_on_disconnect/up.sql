-- Keep the bank connection row (and its import history) when a bank is
-- disconnected or its consent expires (#141).
--
-- disconnected_at: set when the user disconnects; NULL while connected and when
--   consent simply expired (is_active = false, disconnected_at IS NULL).
-- credentials_version: bumped on every credential change (reconnect, token
--   refresh, disconnect). Worker writes are conditional on the version they read,
--   so a reconnect during a sync is never overwritten by stale tokens.
ALTER TABLE bank_providers ADD COLUMN disconnected_at TIMESTAMPTZ;
ALTER TABLE bank_providers ADD COLUMN credentials_version INTEGER NOT NULL DEFAULT 1;
