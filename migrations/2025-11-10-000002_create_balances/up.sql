-- ERC20 balances per (token_address, holder_address).
CREATE TABLE balances (
    token_address BLOB NOT NULL CHECK(length(token_address) = 20),
    holder_address BLOB NOT NULL CHECK(length(holder_address) = 20),
    -- Stored as 32-byte BLOB due to SQLite's 64-bit INTEGER limit. Perform U256 math in application code.
    balance BLOB NOT NULL CHECK(length(balance) = 32),
    PRIMARY KEY (token_address, holder_address)
);

-- Index to speed lookups by holder_address.
CREATE INDEX IF NOT EXISTS idx_balances_holder_address ON balances(holder_address);
