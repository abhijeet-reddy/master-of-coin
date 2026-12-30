-- What an unconfirmed create sent (#261). The transaction can be edited afterwards, and
-- the expense on the provider still has the old title, amounts and people.
ALTER TABLE split_sync_records
    ADD COLUMN unconfirmed_create JSONB;
