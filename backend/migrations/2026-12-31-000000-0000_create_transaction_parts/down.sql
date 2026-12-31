-- Keep one category per transaction: the one of its largest part.
UPDATE transactions t
SET category_id = (
    SELECT p.category_id
    FROM transaction_parts p
    WHERE p.transaction_id = t.id AND p.category_id IS NOT NULL
    ORDER BY ABS(p.amount) DESC, p.position
    LIMIT 1
)
WHERE EXISTS (SELECT 1 FROM transaction_parts p WHERE p.transaction_id = t.id);

DROP TABLE transaction_parts;
