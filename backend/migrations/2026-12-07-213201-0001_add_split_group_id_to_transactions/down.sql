-- Drop the group label. The index goes with the column, but drop it explicitly so a
-- partial revert leaves nothing behind.
DROP INDEX IF EXISTS idx_transactions_split_group_id;

ALTER TABLE transactions DROP COLUMN IF EXISTS split_group_id;
