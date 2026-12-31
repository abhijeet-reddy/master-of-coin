-- The parts one transaction is divided into, each with its own category (#348).
--
-- A transaction has no rows here (it has one category, or none, in transactions.category_id)
-- or two or more, which add up to its amount. While it has parts its own category_id is NULL,
-- so COALESCE(part.category_id, transaction.category_id) is right for both kinds.
CREATE TABLE transaction_parts (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    transaction_id UUID NOT NULL REFERENCES transactions(id) ON DELETE CASCADE,
    -- Deleting a category leaves the part uncategorised, as it does a whole transaction.
    category_id UUID REFERENCES categories(id) ON DELETE SET NULL,
    -- Signed like the transaction.
    amount DECIMAL(19, 2) NOT NULL CHECK (amount <> 0),
    note VARCHAR(255),
    position INTEGER NOT NULL,
    UNIQUE (transaction_id, position)
);

CREATE INDEX idx_transaction_parts_category_id ON transaction_parts(category_id);
