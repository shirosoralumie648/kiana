ALTER TABLE browser_sessions ADD COLUMN id TEXT;
ALTER TABLE browser_sessions ADD COLUMN created_at INTEGER;
ALTER TABLE browser_sessions ADD COLUMN last_used_at INTEGER;
ALTER TABLE browser_sessions ADD COLUMN absolute_at INTEGER;
ALTER TABLE browser_sessions ADD COLUMN browser TEXT;
ALTER TABLE browser_sessions ADD COLUMN os TEXT;
UPDATE browser_sessions SET id=lower(hex(randomblob(16))),absolute_at=expires_at;
CREATE UNIQUE INDEX browser_sessions_public_id ON browser_sessions(id);
CREATE INDEX browser_sessions_account_expiry ON browser_sessions(account_id,expires_at);

CREATE TABLE account_security_events (
    id INTEGER PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    at_ms INTEGER NOT NULL,
    kind TEXT NOT NULL,
    object_id TEXT
) STRICT;
CREATE INDEX account_security_events_owner ON account_security_events(account_id,at_ms DESC,id DESC);
CREATE INDEX account_security_events_expiry ON account_security_events(at_ms);

CREATE TABLE account_deletions (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    requested_at INTEGER NOT NULL,
    due_at INTEGER NOT NULL,
    started_at INTEGER
) STRICT;
CREATE INDEX account_deletions_due ON account_deletions(due_at);

CREATE TRIGGER security_browser_login AFTER INSERT ON browser_sessions
WHEN NEW.created_at IS NOT NULL
BEGIN
    INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
    VALUES(NEW.account_id,NEW.created_at,'login',NEW.id);
END;

CREATE TRIGGER security_device_added AFTER INSERT ON devices
BEGIN
    INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
    VALUES(NEW.account_id,NEW.enrolled_at,'device_paired',NEW.id);
END;
CREATE TRIGGER security_device_revoked AFTER UPDATE OF revoked_at ON devices
WHEN OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
BEGIN
    INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
    VALUES(NEW.account_id,NEW.revoked_at,'device_revoked',NEW.id);
END;

CREATE TRIGGER security_preference_insert AFTER INSERT ON console_preferences
BEGIN
    INSERT INTO account_security_events(account_id,at_ms,kind)
    VALUES(NEW.account_id,CAST(strftime('%s','now') AS INTEGER)*1000,'preferences_changed');
END;
CREATE TRIGGER security_preference_update AFTER UPDATE ON console_preferences
BEGIN
    INSERT INTO account_security_events(account_id,at_ms,kind)
    VALUES(NEW.account_id,CAST(strftime('%s','now') AS INTEGER)*1000,'preferences_changed');
END;

-- A request authorized before the cleanup boundary cannot create a lease,
-- publish another backup pointer, or mint a new usable session afterward.
CREATE TRIGGER account_delete_fence_browser BEFORE INSERT ON browser_sessions
WHEN EXISTS(SELECT 1 FROM account_deletions WHERE account_id=NEW.account_id AND started_at IS NOT NULL)
BEGIN SELECT RAISE(ABORT,'account_deleting'); END;
CREATE TRIGGER account_delete_fence_device BEFORE INSERT ON devices
WHEN EXISTS(SELECT 1 FROM account_deletions WHERE account_id=NEW.account_id AND started_at IS NOT NULL)
BEGIN SELECT RAISE(ABORT,'account_deleting'); END;
CREATE TRIGGER account_delete_fence_lease BEFORE INSERT ON backup_upload_leases
WHEN EXISTS(SELECT 1 FROM account_deletions WHERE account_id=NEW.account_id AND started_at IS NOT NULL)
BEGIN SELECT RAISE(ABORT,'account_deleting'); END;
CREATE TRIGGER account_delete_fence_backup BEFORE INSERT ON backup_parts
WHEN EXISTS(SELECT 1 FROM account_deletions WHERE account_id=NEW.account_id AND started_at IS NOT NULL)
BEGIN SELECT RAISE(ABORT,'account_deleting'); END;
