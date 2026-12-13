-- Split groups: a named set of people that can be picked on a transaction instead of
-- naming each person, mapped onto the provider group the expense should land in.
--
-- Three tables in one migration because they are meaningless apart, and because
-- production runs three unlocked migration runners: fewer migration directories is
-- less surface for the boot race. Every statement is a plain CREATE; there is no
-- backfill and no rewrite of an existing table.

-- The group itself.
CREATE TABLE split_groups (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name VARCHAR(255) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    -- The owner picks a group by name, so two groups with the same name would make
    -- the picker ambiguous. Cheap now, needs a data cleanup later.
    UNIQUE (user_id, name)
);

CREATE INDEX idx_split_groups_user_id ON split_groups(user_id);

-- Membership. MOC `people` rows only: the owner is an implicit member of every group
-- and is never stored here, because MOC never stores a split row for the payer (their
-- share is derived as |amount| - sum(splits) at push time). So a group whose Splitwise
-- counterpart has five members holds four rows here.
CREATE TABLE split_group_members (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    split_group_id UUID NOT NULL REFERENCES split_groups(id) ON DELETE CASCADE,
    person_id UUID NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (split_group_id, person_id)
);

CREATE INDEX idx_split_group_members_group_id ON split_group_members(split_group_id);
CREATE INDEX idx_split_group_members_person_id ON split_group_members(person_id);

-- The provider mapping, mirroring person_split_configs (person -> provider ->
-- external_user_id) as group -> provider -> external_group_id.
--
-- Note the unique key is (split_group_id, split_provider_id), NOT split_group_id
-- alone. person_split_configs is UNIQUE(person_id), i.e. one provider per person
-- ever; mirroring that exactly would forbid a group existing on both Splitwise and
-- SplitPro. The push path already partitions splits by provider, so a per-provider
-- mapping resolves correctly.
CREATE TABLE split_group_configs (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    split_group_id UUID NOT NULL REFERENCES split_groups(id) ON DELETE CASCADE,
    split_provider_id UUID NOT NULL REFERENCES split_providers(id) ON DELETE CASCADE,
    -- The group identifier on the external platform. VARCHAR for symmetry with
    -- person_split_configs.external_user_id; parsed to an integer at push time, and a
    -- value that does not parse is a hard error naming the group, never a silent skip.
    external_group_id VARCHAR(255) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (split_group_id, split_provider_id)
);

CREATE INDEX idx_split_group_configs_group_id ON split_group_configs(split_group_id);
CREATE INDEX idx_split_group_configs_provider_id ON split_group_configs(split_provider_id);

-- updated_at triggers, using the function defined in
-- 2025-10-25-000010_create_triggers. Declared inline here, the way
-- person_split_configs does it, rather than amending that migration.
CREATE TRIGGER update_split_groups_updated_at
    BEFORE UPDATE ON split_groups
    FOR EACH ROW
    EXECUTE FUNCTION update_updated_at_column();

CREATE TRIGGER update_split_group_configs_updated_at
    BEFORE UPDATE ON split_group_configs
    FOR EACH ROW
    EXECUTE FUNCTION update_updated_at_column();
