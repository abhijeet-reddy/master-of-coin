-- Remember which bank link a re-import took over (#58).
--
-- Re-importing a bank transaction whose transaction is in the trash moves its
-- bank_sync_records row onto the new transaction (#141). Without this table the
-- trashed transaction forgets it was ever linked, so restoring it later gives two
-- live transactions for one bank transaction. A restore now looks here: it is
-- refused while the newer copy is live, and takes the link back otherwise.
-- A new table, so no existing row can violate anything.
CREATE TABLE bank_sync_superseded_links (
    transaction_id UUID PRIMARY KEY REFERENCES transactions(id) ON DELETE CASCADE,
    bank_sync_record_id UUID NOT NULL REFERENCES bank_sync_records(id) ON DELETE CASCADE,
    superseded_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_bank_sync_superseded_links_record_id
    ON bank_sync_superseded_links(bank_sync_record_id);
