-- Investment accounts valued by units x market price (#418, part 1 of #379).
--
-- The value of such an account is worked out from these tables and never booked as a
-- transaction. See .agents/features/units-and-price/design.md.

-- How an account's value is set, and from which day. An account without a row is worth the
-- sum of its transactions, as every account was before.
CREATE TABLE account_value_periods (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    -- UNITS: units x price + cash. LEDGER: opening_balance + later transactions.
    method TEXT NOT NULL CHECK (method IN ('UNITS', 'LEDGER')),
    starts_on DATE NOT NULL,
    -- LEDGER only: the value taken over from the units.
    opening_balance DECIMAL(19, 2) NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX idx_account_value_periods_account_id ON account_value_periods(account_id);

CREATE TABLE holdings (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    period_id UUID NOT NULL REFERENCES account_value_periods(id) ON DELETE CASCADE,
    symbol VARCHAR(32) NOT NULL,
    exchange VARCHAR(16) NOT NULL,
    name VARCHAR(255) NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('STOCK', 'FUND', 'CRYPTO')),
    -- What its price is in.
    currency currency_code NOT NULL,
    -- The market quotes it in pence, a hundredth of the currency.
    quoted_in_pence BOOLEAN NOT NULL DEFAULT FALSE,
    -- What one unit of the price currency buys in the account's currency, and its day.
    rate DECIMAL(28, 10) NOT NULL CHECK (rate > 0),
    rate_day DATE NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (period_id, symbol, exchange)
);

-- Everything that changed the units or the cash, by day. The units and the cash held on a
-- day are the sums up to it.
CREATE TABLE holding_changes (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    period_id UUID NOT NULL REFERENCES account_value_periods(id) ON DELETE CASCADE,
    -- NULL when only the cash changed.
    holding_id UUID REFERENCES holdings(id) ON DELETE CASCADE,
    day DATE NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('START', 'BUY', 'SELL', 'CORRECTION', 'CASH')),
    units DECIMAL(28, 10) NOT NULL DEFAULT 0,
    -- In the account's currency.
    cash_amount DECIMAL(19, 2) NOT NULL DEFAULT 0,
    note VARCHAR(500),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CHECK (holding_id IS NOT NULL OR units = 0)
);
CREATE INDEX idx_holding_changes_period_id ON holding_changes(period_id);
CREATE INDEX idx_holding_changes_holding_id ON holding_changes(holding_id);

-- One price per symbol and day, as the market quotes it: each holding says which currency
-- that is in, and whether it is in pence. Kept per user: each fetches with their own key,
-- and the price source doesn't allow sharing what it returns.
CREATE TABLE market_prices (
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    symbol VARCHAR(32) NOT NULL,
    exchange VARCHAR(16) NOT NULL,
    day DATE NOT NULL,
    price DECIMAL(28, 10) NOT NULL CHECK (price > 0),
    source TEXT NOT NULL CHECK (source IN ('EODHD', 'ALPHA_VANTAGE', 'USER')),
    PRIMARY KEY (user_id, symbol, exchange, day)
);

-- When each symbol was last asked for, and what went wrong.
CREATE TABLE price_checks (
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    symbol VARCHAR(32) NOT NULL,
    exchange VARCHAR(16) NOT NULL,
    checked_at TIMESTAMPTZ NOT NULL,
    error TEXT,
    PRIMARY KEY (user_id, symbol, exchange)
);

CREATE TABLE price_source_keys (
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    source TEXT NOT NULL CHECK (source IN ('EODHD', 'ALPHA_VANTAGE')),
    encrypted_key TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, source)
);
