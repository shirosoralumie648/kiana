CREATE TABLE console_preferences (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    theme TEXT CHECK(theme IS NULL OR theme IN ('system', 'light', 'dark')),
    language TEXT CHECK(language IS NULL OR language IN ('zh-CN', 'en')),
    setup_hidden INTEGER NOT NULL DEFAULT 0 CHECK(setup_hidden IN (0,1))
);
