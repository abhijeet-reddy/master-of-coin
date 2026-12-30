-- The account a user prefers for each currency (#42): pulled expenses are booked there and
-- new transactions start on it. No row means no preference.
CREATE TABLE user_default_accounts (
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    currency currency_code NOT NULL,
    account_id UUID NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, currency)
);

CREATE INDEX idx_user_default_accounts_account_id ON user_default_accounts(account_id);
