-- Reverse of the split groups tables. Dropped in dependency order.
--
-- Note: the transactions.split_group_id FK is added by the NEXT migration, so this
-- one must be reverted after that one. `diesel migration revert` does that by
-- default; reverting out of order fails on the dependent constraint rather than
-- silently dropping the column's target.

DROP TRIGGER IF EXISTS update_split_group_configs_updated_at ON split_group_configs;
DROP TRIGGER IF EXISTS update_split_groups_updated_at ON split_groups;

DROP INDEX IF EXISTS idx_split_group_configs_provider_id;
DROP INDEX IF EXISTS idx_split_group_configs_group_id;
DROP TABLE IF EXISTS split_group_configs;

DROP INDEX IF EXISTS idx_split_group_members_person_id;
DROP INDEX IF EXISTS idx_split_group_members_group_id;
DROP TABLE IF EXISTS split_group_members;

DROP INDEX IF EXISTS idx_split_groups_user_id;
DROP TABLE IF EXISTS split_groups;
