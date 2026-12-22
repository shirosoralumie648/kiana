ALTER TABLE backup_parts ADD COLUMN family TEXT;
CREATE INDEX backup_parts_family ON backup_parts(account_id,family,stream);
CREATE TABLE backup_retention (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    max_versions INTEGER NOT NULL CHECK(max_versions BETWEEN 0 AND 20)
) STRICT;
