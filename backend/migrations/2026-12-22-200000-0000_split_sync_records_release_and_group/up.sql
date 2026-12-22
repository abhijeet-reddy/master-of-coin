-- Keep MOC and the split provider in sync when a transaction stops being split or
-- stops being grouped (#109, #111; PRINCIPLES.md principle 1).
--
-- released_transaction_id: set when emptying a transaction's splits releases the
--   remote expense its sync records pointed at. The record is detached from its split
--   row (transaction_split_id becomes NULL, so the split can be deleted without the
--   ON DELETE CASCADE destroying the only pointer to the expense) and anchored on the
--   transaction instead. It lives until the provider-side delete succeeds; a failed
--   delete leaves it 'failed' with the reason, visible and retryable.
-- external_group_id: the provider group the expense was last pushed into, NULL when
--   it was pushed with no group or before this column existed. Clearing the split
--   group moves the expense out of a group MOC put it in, and never out of one it was
--   put in by hand.
--
-- Every existing row has a transaction_split_id, so the CHECK holds for all of them.
ALTER TABLE split_sync_records
    ADD COLUMN released_transaction_id UUID REFERENCES transactions(id) ON DELETE CASCADE;
ALTER TABLE split_sync_records ALTER COLUMN transaction_split_id DROP NOT NULL;
ALTER TABLE split_sync_records
    ADD CONSTRAINT check_split_sync_record_anchor
    CHECK (transaction_split_id IS NOT NULL OR released_transaction_id IS NOT NULL);
ALTER TABLE split_sync_records ADD COLUMN external_group_id VARCHAR(255);

CREATE INDEX idx_split_sync_records_released_transaction_id
    ON split_sync_records(released_transaction_id)
    WHERE released_transaction_id IS NOT NULL;
