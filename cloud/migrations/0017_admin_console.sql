CREATE TABLE admin_revisions (
    revision INTEGER PRIMARY KEY,
    actor TEXT NOT NULL,
    at INTEGER NOT NULL,
    operation TEXT NOT NULL,
    value TEXT NOT NULL CHECK(json_valid(value))
) STRICT;

CREATE TABLE admin_account_controls (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    disabled INTEGER NOT NULL CHECK(disabled IN(0,1)),
    daily_limit INTEGER CHECK(daily_limit IS NULL OR daily_limit BETWEEN 1 AND 1000000)
) STRICT;

CREATE TABLE admin_account_audit (
    event_id INTEGER PRIMARY KEY,
    actor TEXT NOT NULL,
    at INTEGER NOT NULL,
    account_id TEXT NOT NULL,
    before_value TEXT NOT NULL CHECK(json_valid(before_value)),
    after_value TEXT NOT NULL CHECK(json_valid(after_value))
) STRICT;

CREATE TRIGGER admin_disable_insert AFTER INSERT ON admin_account_controls WHEN NEW.disabled=1
BEGIN
    DELETE FROM browser_sessions WHERE account_id=NEW.account_id;
    UPDATE devices SET revoked_at=coalesce(revoked_at,cast(strftime('%s','now') AS INTEGER)*1000)
      WHERE account_id=NEW.account_id;
END;
CREATE TRIGGER admin_disable_update AFTER UPDATE ON admin_account_controls WHEN NEW.disabled=1
BEGIN
    DELETE FROM browser_sessions WHERE account_id=NEW.account_id;
    UPDATE devices SET revoked_at=coalesce(revoked_at,cast(strftime('%s','now') AS INTEGER)*1000)
      WHERE account_id=NEW.account_id;
END;

CREATE TRIGGER admin_apply_account_event AFTER INSERT ON admin_account_audit
BEGIN
    INSERT INTO admin_account_controls(account_id,disabled,daily_limit)
    VALUES (NEW.account_id,json_extract(NEW.after_value,'$.disabled'),json_extract(NEW.after_value,'$.dailyLimit'))
    ON CONFLICT(account_id) DO UPDATE SET disabled=excluded.disabled,daily_limit=excluded.daily_limit;
END;
