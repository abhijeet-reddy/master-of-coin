-- Transactions that are a payment between the user and other people (#364). The splits, which
-- add up to the whole amount, say whose balances it settles.
CREATE TABLE payments (
    transaction_id UUID PRIMARY KEY REFERENCES transactions(id) ON DELETE CASCADE,
    -- Who sent or received the money. NULL when it was not recorded
    person_id UUID REFERENCES people(id) ON DELETE RESTRICT
);

CREATE INDEX idx_payments_person_id ON payments(person_id);

-- Money that came in on an own account and belongs to other people in full was a repayment.
-- An expense split in full stays one: it may be something bought for them.
INSERT INTO payments (transaction_id)
SELECT t.id
FROM transactions t
JOIN accounts a ON a.id = t.account_id
JOIN (
    SELECT transaction_id, SUM(amount) AS total, BOOL_AND(amount < 0) AS all_reduce
    FROM transaction_splits
    GROUP BY transaction_id
) s ON s.transaction_id = t.id
WHERE t.amount > 0
  AND a.type <> 'DEBT'
  AND s.all_reduce
  AND s.total = -t.amount
  AND NOT EXISTS (SELECT 1 FROM transaction_parts p WHERE p.transaction_id = t.id)
  AND NOT EXISTS (
      SELECT 1 FROM transfers tr
      WHERE tr.from_transaction_id = t.id OR tr.to_transaction_id = t.id
  );
