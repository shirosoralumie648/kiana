-- Trusted push devices outlive the short browser login. A device token is
-- stored only as a digest and can be revoked from the account page.
ALTER TABLE pm_push ADD COLUMN items TEXT NOT NULL DEFAULT '[]';
ALTER TABLE pm_push ADD COLUMN resolved TEXT NOT NULL DEFAULT '{}';
ALTER TABLE pm_push ADD COLUMN resolved_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push ADD COLUMN deferred TEXT NOT NULL DEFAULT '[]';
ALTER TABLE pm_push ADD COLUMN deferred_until INTEGER;
ALTER TABLE pm_push ADD COLUMN last_delivered_at INTEGER;
ALTER TABLE pm_push ADD COLUMN last_failure_at INTEGER;
ALTER TABLE pm_push ADD COLUMN failure_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push ADD COLUMN test_pending INTEGER NOT NULL DEFAULT 0 CHECK (test_pending IN (0,1));

CREATE TABLE pm_push_device (
  session_digest TEXT PRIMARY KEY,
  id TEXT NOT NULL UNIQUE,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  desk TEXT NOT NULL,
  name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 64),
  platform TEXT NOT NULL CHECK(platform IN ('ios','android','desktop','other')),
  endpoint TEXT NOT NULL UNIQUE CHECK(length(endpoint) <= 2048),
  created_at INTEGER NOT NULL,
  last_used_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  event TEXT CHECK (event IN ('approval','accepted','review')),
  revision INTEGER NOT NULL DEFAULT 0,
  combine INTEGER NOT NULL DEFAULT 0 CHECK (combine IN (0,1)),
  hold_until INTEGER NOT NULL DEFAULT 0,
  due_at INTEGER,
  pending TEXT NOT NULL DEFAULT '{}',
  delivered_count INTEGER NOT NULL DEFAULT 0,
  urgent TEXT CHECK (urgent IN ('approval','review')),
  urgent_until INTEGER NOT NULL DEFAULT 0,
  ticket_hint TEXT,
  items TEXT NOT NULL DEFAULT '[]',
  resolved TEXT NOT NULL DEFAULT '{}',
  resolved_at INTEGER NOT NULL DEFAULT 0,
  deferred TEXT NOT NULL DEFAULT '[]',
  deferred_until INTEGER,
  last_delivered_at INTEGER,
  last_failure_at INTEGER,
  failure_count INTEGER NOT NULL DEFAULT 0,
  test_pending INTEGER NOT NULL DEFAULT 0 CHECK (test_pending IN (0,1))
) STRICT;

CREATE INDEX push_device_by_account ON pm_push_device(account_id,expires_at);
CREATE INDEX push_device_by_desk ON pm_push_device(desk,expires_at);
CREATE INDEX push_device_pending ON pm_push_device(desk,due_at) WHERE due_at IS NOT NULL;
CREATE INDEX push_device_deferred ON pm_push_device(desk,deferred_until)
  WHERE deferred_until IS NOT NULL;

CREATE TABLE pm_push_preference (
  desk TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  approval INTEGER NOT NULL DEFAULT 1 CHECK (approval IN (0,1)),
  accepted INTEGER NOT NULL DEFAULT 1 CHECK (accepted IN (0,1)),
  review INTEGER NOT NULL DEFAULT 1 CHECK (review IN (0,1)),
  projects TEXT NOT NULL DEFAULT '[]',
  quiet_start INTEGER CHECK (quiet_start BETWEEN 0 AND 1439),
  quiet_end INTEGER CHECK (quiet_end BETWEEN 0 AND 1439),
  quiet_offset INTEGER NOT NULL DEFAULT 0 CHECK (quiet_offset BETWEEN -840 AND 840),
  urgent_exempt INTEGER NOT NULL DEFAULT 1 CHECK (urgent_exempt IN (0,1)),
  updated_at INTEGER NOT NULL,
  CHECK((quiet_start IS NULL AND quiet_end IS NULL) OR
        (quiet_start IS NOT NULL AND quiet_end IS NOT NULL AND quiet_start <> quiet_end))
) STRICT;

CREATE INDEX push_preference_owner ON pm_push_preference(account_id);
