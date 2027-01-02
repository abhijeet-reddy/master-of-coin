-- Which column is which in a bank's CSV, as the user matched them (#445). One per set of
-- column names, so the next file with the same columns needs no questions.
CREATE TABLE csv_layouts (
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- The column names, one per line, in lower case
    header TEXT NOT NULL,
    -- The names can be longer than an index entry may be
    header_key TEXT NOT NULL GENERATED ALWAYS AS (md5(header)) STORED,
    picks JSONB NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, header_key)
);
