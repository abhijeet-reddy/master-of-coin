-- Drift items the user chose to leave as they are (#41). A drifted item names both sides, an item
-- missing on the provider only the transaction, and an item missing here only the expense.
CREATE TABLE ignored_drift_items (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    transaction_id UUID REFERENCES transactions(id) ON DELETE CASCADE,
    provider_type split_provider_type,
    external_expense_id VARCHAR(255),
    -- The amounts and shares that were ignored. The item comes back when they change.
    difference TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CONSTRAINT ignored_drift_items_names_a_side
        CHECK (transaction_id IS NOT NULL OR external_expense_id IS NOT NULL),
    CONSTRAINT ignored_drift_items_expense_has_provider
        CHECK ((provider_type IS NULL) = (external_expense_id IS NULL)),
    CONSTRAINT ignored_drift_items_once_per_item
        UNIQUE NULLS NOT DISTINCT (user_id, transaction_id, provider_type, external_expense_id)
);

CREATE INDEX idx_ignored_drift_items_transaction_id ON ignored_drift_items(transaction_id);
