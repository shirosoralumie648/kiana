CREATE TABLE notice_emails (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    address TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    verified_at INTEGER,
    blocked_at INTEGER,
    blocked_reason TEXT CHECK(blocked_reason IN ('bounce','complaint')),
    billing INTEGER NOT NULL DEFAULT 0 CHECK(billing IN (0,1)),
    challenge_digest TEXT,
    challenge_at INTEGER,
    PRIMARY KEY (account_id,id),
    UNIQUE(account_id,address)
) STRICT;
CREATE UNIQUE INDEX notice_billing_address ON notice_emails(account_id) WHERE billing=1;
CREATE UNIQUE INDEX notice_email_challenge ON notice_emails(challenge_digest) WHERE challenge_digest IS NOT NULL;

CREATE TABLE notice_preferences (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    category TEXT NOT NULL CHECK(category IN ('action','billing','security','progress','product')),
    inbox INTEGER NOT NULL CHECK(inbox IN (0,1)),
    email INTEGER NOT NULL CHECK(email IN (0,1)),
    push INTEGER NOT NULL CHECK(push IN (0,1)),
    PRIMARY KEY(account_id,category),
    CHECK(category NOT IN ('billing','security') OR inbox=1)
) STRICT;
CREATE TABLE notice_quiet (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    start_minute INTEGER CHECK(start_minute BETWEEN 0 AND 1439),
    end_minute INTEGER CHECK(end_minute BETWEEN 0 AND 1439),
    offset_minute INTEGER NOT NULL CHECK(offset_minute BETWEEN -840 AND 840),
    CHECK((start_minute IS NULL AND end_minute IS NULL) OR
          (start_minute IS NOT NULL AND end_minute IS NOT NULL AND start_minute<>end_minute))
) STRICT;

CREATE TABLE notice_events (
    id INTEGER PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    category TEXT NOT NULL CHECK(category IN ('action','billing','security','progress','product')),
    kind TEXT NOT NULL CHECK(kind IN ('invitation','billing_due','balance_low','device_paired',
      'device_revoked','api_key_created','api_key_disabled','api_key_rotated','api_key_deleted',
      'task_progress','product_announcement')),
    source_id TEXT NOT NULL CHECK(length(source_id) BETWEEN 1 AND 96),
    at_ms INTEGER NOT NULL,
    in_inbox INTEGER NOT NULL CHECK(in_inbox IN (0,1)),
    read_at INTEGER,
    UNIQUE(account_id,kind,source_id)
) STRICT;
CREATE INDEX notice_inbox_order ON notice_events(account_id,in_inbox,id DESC);

CREATE TABLE notice_delivery (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    category TEXT NOT NULL CHECK(category IN ('action','billing','security','progress','product')),
    channel TEXT NOT NULL CHECK(channel IN ('email','push')),
    closed_at INTEGER NOT NULL,
    id TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
    address_id TEXT,
    due_at INTEGER NOT NULL,
    lease_until INTEGER NOT NULL DEFAULT 0,
    attempts INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','sent','failed','cancelled')),
    last_result TEXT CHECK(last_result IN ('accepted','temporary','rejected','not_configured','disabled','no_target','expired')),
    updated_at INTEGER,
    -- One group per category, channel and closed fifteen-minute window.
    PRIMARY KEY(account_id,category,channel,closed_at)
) STRICT;
CREATE INDEX notice_delivery_due ON notice_delivery(state,due_at,lease_until);

CREATE TRIGGER notice_record_channels AFTER INSERT ON notice_events BEGIN
    INSERT OR IGNORE INTO notice_delivery(account_id,category,channel,closed_at,due_at)
      SELECT NEW.account_id,NEW.category,channel,(NEW.at_ms/900000+1)*900000,(NEW.at_ms/900000+1)*900000
      FROM (SELECT 'email' AS channel,email AS enabled FROM notice_preferences
              WHERE account_id=NEW.account_id AND category=NEW.category
            UNION ALL
            SELECT 'push' AS channel,push AS enabled FROM notice_preferences
              WHERE account_id=NEW.account_id AND category=NEW.category)
      WHERE enabled=1;
END;

CREATE TRIGGER notices_security_event AFTER INSERT ON account_security_events
WHEN NEW.kind IN ('device_paired','device_revoked','api_key_created','api_key_disabled',
                  'api_key_rotated','api_key_deleted')
BEGIN
  INSERT OR IGNORE INTO notice_events(account_id,category,kind,source_id,at_ms,in_inbox)
  VALUES(NEW.account_id,'security',NEW.kind,'security_'||NEW.id,NEW.at_ms,1);
END;

CREATE UNIQUE INDEX notice_email_public_id ON notice_emails(id);

CREATE TRIGGER notices_quota_event AFTER INSERT ON model_quota_notices
BEGIN
  INSERT OR IGNORE INTO notice_events(account_id,category,kind,source_id,at_ms,in_inbox)
  VALUES(NEW.account_id,'billing','balance_low',
    'quota_'||NEW.window||'_'||NEW.started_ms||'_'||NEW.percent,
    CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER),1);
END;

CREATE TABLE notice_email_suppression (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    address_hash TEXT NOT NULL,
    PRIMARY KEY(account_id,address_hash)
) STRICT;

CREATE TABLE notice_push_pending (
    session_digest TEXT PRIMARY KEY REFERENCES pm_push(session_digest) ON DELETE CASCADE,
    at_ms INTEGER NOT NULL
) STRICT;

CREATE TRIGGER notice_push_does_not_transfer
BEFORE UPDATE OF session_digest ON pm_push WHEN OLD.session_digest<>NEW.session_digest
BEGIN
  DELETE FROM notice_push_pending WHERE session_digest=OLD.session_digest;
END;
