CREATE TABLE backup_garbage (
    object_key TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    queued_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX backup_garbage_account ON backup_garbage(account_id,queued_ms);

-- Persist object deletion in the same D1 transaction as removing its pointer.
CREATE TRIGGER backup_parts_gc AFTER DELETE ON backup_parts
BEGIN
    INSERT OR IGNORE INTO backup_garbage(object_key,account_id,queued_ms)
    VALUES (OLD.object_key,OLD.account_id,OLD.created_ms);
END;

CREATE TABLE backup_upload_leases (
    object_key TEXT PRIMARY KEY,
    account_id TEXT NOT NULL,
    started_ms INTEGER NOT NULL
) STRICT;
CREATE INDEX backup_leases_account ON backup_upload_leases(account_id,started_ms);

CREATE TABLE backup_resets (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL
) STRICT;
ALTER TABLE backup_upload_leases ADD COLUMN generation INTEGER NOT NULL DEFAULT 0;

-- Invalidate uploads already in flight and retire all old backup pointers.
CREATE TRIGGER backup_reset_first AFTER INSERT ON backup_resets
BEGIN
    DELETE FROM backup_parts WHERE account_id=NEW.account_id;
END;
CREATE TRIGGER backup_reset_next AFTER UPDATE ON backup_resets
BEGIN
    DELETE FROM backup_parts WHERE account_id=NEW.account_id;
END;
