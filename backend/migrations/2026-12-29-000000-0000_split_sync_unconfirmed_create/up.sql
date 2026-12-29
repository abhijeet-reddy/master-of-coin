-- A create was sent to the provider and its outcome is unknown, so the provider may hold
-- an expense this record does not name (#240). Only read while external_expense_id is NULL.
ALTER TABLE split_sync_records
    ADD COLUMN create_unconfirmed BOOLEAN NOT NULL DEFAULT FALSE;

-- Creates that failed that way before the column existed, by the reason they stored.
UPDATE split_sync_records
SET create_unconfirmed = TRUE
WHERE sync_status = 'failed'
  AND external_expense_id IS NULL
  AND (last_error LIKE 'Network error: %'
    OR last_error LIKE 'API error: %'
    OR last_error LIKE 'Invalid response from provider: %');
