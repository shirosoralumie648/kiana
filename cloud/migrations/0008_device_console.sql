ALTER TABLE devices ADD COLUMN last_seen_at INTEGER;
CREATE INDEX devices_console_history ON devices(account_id, persistent, enrolled_at, id);
