-- Which brokerage account a connection's key belongs to, as "<environment>:<account number>" (#390).
-- NULL until the next sync for connections made before this column existed.
ALTER TABLE investment_providers ADD COLUMN external_account_ref TEXT;
