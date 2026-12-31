-- Vesting schedules (part 2 of #379): units that arrive on a later day. They are in no
-- balance until the user says how many were received.
CREATE TABLE vests (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    holding_id UUID NOT NULL REFERENCES holdings(id) ON DELETE CASCADE,
    grant_name VARCHAR(100),
    day DATE NOT NULL,
    units DECIMAL(28, 10) NOT NULL CHECK (units > 0),
    status TEXT NOT NULL DEFAULT 'SCHEDULED' CHECK (status IN ('SCHEDULED', 'RECEIVED', 'NOT_VESTED')),
    -- "Not yet": don't ask before this day.
    ask_again_on DATE,
    answered_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CHECK ((status = 'SCHEDULED') = (answered_at IS NULL))
);
CREATE INDEX idx_vests_holding_id ON vests(holding_id);

ALTER TABLE holding_changes DROP CONSTRAINT holding_changes_kind_check;
ALTER TABLE holding_changes ADD CONSTRAINT holding_changes_kind_check
    CHECK (kind IN ('START', 'BUY', 'SELL', 'CORRECTION', 'CASH', 'VEST'));
-- Unique: the units of a vest can be added once only.
ALTER TABLE holding_changes ADD COLUMN vest_id UUID UNIQUE REFERENCES vests(id) ON DELETE CASCADE;
