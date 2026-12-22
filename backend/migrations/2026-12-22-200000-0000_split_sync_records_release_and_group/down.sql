-- Released records have no split row to hang off, so they cannot survive the NOT NULL.
DROP INDEX IF EXISTS idx_split_sync_records_released_transaction_id;
DELETE FROM split_sync_records WHERE transaction_split_id IS NULL;
ALTER TABLE split_sync_records DROP COLUMN external_group_id;
ALTER TABLE split_sync_records DROP CONSTRAINT check_split_sync_record_anchor;
ALTER TABLE split_sync_records ALTER COLUMN transaction_split_id SET NOT NULL;
ALTER TABLE split_sync_records DROP COLUMN released_transaction_id;
