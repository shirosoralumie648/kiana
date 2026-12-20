-- Browser-only Web Push. No keys for encrypting payloads are needed.
-- Each endpoint is a capability. It must never appear in a status response.
CREATE TABLE pm_push (
  session_digest TEXT PRIMARY KEY REFERENCES browser_sessions(digest) ON DELETE CASCADE,
  desk TEXT NOT NULL,
  endpoint TEXT NOT NULL UNIQUE CHECK (length(endpoint) <= 2048),
  expires_at INTEGER NOT NULL,
  event TEXT CHECK (event IN ('approval','accepted','review')),
  revision INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX push_by_desk ON pm_push(desk, expires_at);
