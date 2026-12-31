DROP TRIGGER investment_providers_forget_zerodha ON investment_providers;
DROP FUNCTION forget_unused_zerodha_connection();

DELETE FROM market_prices WHERE source IN ('INDIA_EXCHANGES', 'AMFI', 'ZERODHA', 'COST');
ALTER TABLE market_prices DROP CONSTRAINT market_prices_source_check;
ALTER TABLE market_prices ADD CONSTRAINT market_prices_source_check
    CHECK (source IN ('EODHD', 'ALPHA_VANTAGE', 'USER'));

ALTER TABLE holdings DROP COLUMN average_price;
ALTER TABLE investment_providers
    DROP COLUMN product,
    DROP COLUMN units_read_at,
    DROP COLUMN read_problem;
DROP TABLE zerodha_connections;
