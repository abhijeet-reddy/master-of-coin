-- Client-supplied idempotency keys for POST /transactions (#124).
--
-- A client that times out cannot tell whether its create committed. If it resends
-- the same request with the same `Idempotency-Key`, the server answers with the
-- transaction the first request created instead of writing (and pushing) a
-- duplicate. A new table, so no existing row can violate anything.
CREATE TABLE transaction_idempotency_keys (
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    idempotency_key VARCHAR(255) NOT NULL,
    transaction_id UUID NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, idempotency_key)
);

CREATE INDEX idx_transaction_idempotency_keys_transaction_id
    ON transaction_idempotency_keys(transaction_id);
