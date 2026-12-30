-- The older rule cannot hold these rows.
DELETE FROM ignored_drift_items WHERE provider_type IS NOT NULL AND external_expense_id IS NULL;

ALTER TABLE ignored_drift_items
    DROP CONSTRAINT ignored_drift_items_expense_has_provider,
    ADD CONSTRAINT ignored_drift_items_expense_has_provider
        CHECK ((provider_type IS NULL) = (external_expense_id IS NULL));
