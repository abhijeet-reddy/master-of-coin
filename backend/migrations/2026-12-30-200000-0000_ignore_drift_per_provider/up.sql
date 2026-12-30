-- A transaction split across providers can be missing on just one of them (#340). That item has a
-- provider but no expense, so only an expense without a provider is refused now.
ALTER TABLE ignored_drift_items
    DROP CONSTRAINT ignored_drift_items_expense_has_provider,
    ADD CONSTRAINT ignored_drift_items_expense_has_provider
        CHECK (external_expense_id IS NULL OR provider_type IS NOT NULL);
