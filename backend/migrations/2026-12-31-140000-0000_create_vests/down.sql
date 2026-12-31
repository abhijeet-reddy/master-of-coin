-- Units that were received stay, as units bought.
ALTER TABLE holding_changes DROP COLUMN vest_id;
UPDATE holding_changes SET kind = 'BUY' WHERE kind = 'VEST';
ALTER TABLE holding_changes DROP CONSTRAINT holding_changes_kind_check;
ALTER TABLE holding_changes ADD CONSTRAINT holding_changes_kind_check
    CHECK (kind IN ('START', 'BUY', 'SELL', 'CORRECTION', 'CASH'));
DROP TABLE vests;
