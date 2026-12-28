-- When the bank's consent lapses, as reported by the provider (#169). Refreshed on
-- connect and on each successful sync. NULL: not known yet, or the bank gives none.
ALTER TABLE bank_providers ADD COLUMN consent_expires_at TIMESTAMPTZ;
