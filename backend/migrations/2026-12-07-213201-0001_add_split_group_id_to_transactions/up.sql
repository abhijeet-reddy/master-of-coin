-- Label a transaction with the split group it was split by.
--
-- NULLABLE, which is what keeps today's free-form splits working untouched: a NULL
-- split_group_id is exactly the current behaviour.
--
-- ON DELETE SET NULL, deliberately NOT CASCADE. CASCADE here would delete
-- TRANSACTIONS when a group is deleted, silently destroying ledger rows. Deleting a
-- group must orphan the label and nothing else.
--
-- Appended last, after deleted_at. Diesel matches Queryable by column position, so
-- schema.rs and the Transaction struct must carry it in this same position.
ALTER TABLE transactions
    ADD COLUMN split_group_id UUID REFERENCES split_groups(id) ON DELETE SET NULL;

-- Partial index: the overwhelming majority of rows are NULL (every transaction that
-- predates this feature, plus every free-form split), and the only queries are
-- "transactions in this group".
CREATE INDEX idx_transactions_split_group_id
    ON transactions(split_group_id)
    WHERE split_group_id IS NOT NULL;
