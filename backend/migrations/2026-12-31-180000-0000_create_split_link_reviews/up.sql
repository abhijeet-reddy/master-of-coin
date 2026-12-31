-- What a save still has to do on a split provider, or to ask the user (#365).
--
-- A row is written with the transaction, in the same database transaction, and removed once its
-- choice is carried out. So a crash or a failure in between leaves the row, never a silent gap.
-- Transactions that exist already get no row.
CREATE TABLE split_link_reviews (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    transaction_id UUID NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    split_provider_id UUID NOT NULL REFERENCES split_providers(id) ON DELETE CASCADE,
    -- What the user or the client chose. NULL when it has to be asked.
    choice JSONB,
    reason VARCHAR(20) NOT NULL
        CHECK (reason IN ('not_asked', 'unreachable', 'link_failed', 'changed')),
    -- What went wrong, in words, for 'link_failed'
    detail TEXT,
    -- The choice was tried and failed
    attempted BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT split_link_reviews_once_per_provider UNIQUE (transaction_id, split_provider_id)
);

CREATE INDEX idx_split_link_reviews_user_id ON split_link_reviews(user_id);
