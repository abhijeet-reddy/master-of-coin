-- Zerodha as an investment provider (#425). See .agents/features/zerodha/design.md.

-- One per user, shared by the Kite and the Coin account: a new sign-in with the same API
-- key ends the previous session. The key, the secret and the token are encrypted.
CREATE TABLE zerodha_connections (
    user_id UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    -- The API key and secret that have signed in before.
    app_key TEXT,
    -- Entered, but not signed in with yet. Replaces app_key once that worked.
    new_app_key TEXT,
    session TEXT,
    session_ends_at TIMESTAMPTZ,
    -- Whose holdings these are at Zerodha. Never logged or returned.
    client_id TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CHECK ((session IS NULL) = (session_ends_at IS NULL))
);

ALTER TABLE investment_providers
    -- What the account follows at Zerodha: shares (KITE) or mutual funds (COIN).
    ADD COLUMN product TEXT CHECK (product IN ('KITE', 'COIN')),
    -- When the units were last read.
    ADD COLUMN units_read_at TIMESTAMPTZ,
    -- What went wrong or was left out then.
    ADD COLUMN read_problem TEXT;

-- What was paid for one unit on average, as the provider reports it.
ALTER TABLE holdings ADD COLUMN average_price DECIMAL(28, 10);

ALTER TABLE market_prices DROP CONSTRAINT market_prices_source_check;
ALTER TABLE market_prices ADD CONSTRAINT market_prices_source_check
    CHECK (source IN ('EODHD', 'ALPHA_VANTAGE', 'USER', 'INDIA_EXCHANGES', 'AMFI', 'ZERODHA', 'COST'));

-- The key goes with the last account that uses it, however that account is removed.
CREATE FUNCTION forget_unused_zerodha_connection() RETURNS TRIGGER AS $$
BEGIN
    DELETE FROM zerodha_connections c
    WHERE c.user_id = OLD.user_id
      AND NOT EXISTS (
          SELECT 1 FROM investment_providers p
          WHERE p.user_id = OLD.user_id AND p.provider_type::text = 'ZERODHA'
      );
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER investment_providers_forget_zerodha
    AFTER DELETE ON investment_providers
    FOR EACH ROW WHEN (OLD.product IS NOT NULL)
    EXECUTE FUNCTION forget_unused_zerodha_connection();
