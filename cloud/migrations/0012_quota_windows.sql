ALTER TABLE model_requests ADD COLUMN quota_reserved_micros INTEGER;

CREATE TABLE model_quota_window (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    starts_at INTEGER NOT NULL
) STRICT;

CREATE TABLE model_quota_soft (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    unit TEXT NOT NULL CHECK(unit IN ('requests','cost_micros')),
    five_hour INTEGER,
    weekly INTEGER,
    monthly INTEGER
) STRICT;

CREATE TABLE model_quota_notices (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    window TEXT NOT NULL,
    started_ms INTEGER NOT NULL,
    percent INTEGER NOT NULL CHECK(percent IN (75,90)),
    PRIMARY KEY(account_id,window,started_ms,percent)
) STRICT;

-- Each opt-in binds to an existing authenticated push subscription.
CREATE TABLE model_quota_push (
    session_digest TEXT PRIMARY KEY REFERENCES pm_push(session_digest) ON DELETE CASCADE,
    opted_at INTEGER NOT NULL,
    pending INTEGER NOT NULL DEFAULT 0 CHECK(pending IN (0,1))
) STRICT;

CREATE TRIGGER quota_push_does_not_transfer
BEFORE UPDATE OF session_digest ON pm_push WHEN OLD.session_digest<>NEW.session_digest
BEGIN
  DELETE FROM model_quota_push WHERE session_digest=OLD.session_digest;
END;
