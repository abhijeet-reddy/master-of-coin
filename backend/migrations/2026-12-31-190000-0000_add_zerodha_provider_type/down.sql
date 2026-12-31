-- PostgreSQL can't drop an enum value, so recreate the type without ZERODHA.
DELETE FROM investment_providers WHERE provider_type = 'ZERODHA';
ALTER TABLE investment_providers ALTER COLUMN provider_type TYPE TEXT;
DROP TYPE investment_provider_type;
CREATE TYPE investment_provider_type AS ENUM ('TRADING_212');
ALTER TABLE investment_providers
    ALTER COLUMN provider_type TYPE investment_provider_type
    USING provider_type::investment_provider_type;
