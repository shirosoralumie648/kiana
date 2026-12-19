-- Secret bearers and device codes only appear here as SHA-256 digests.
CREATE TABLE accounts (
  id TEXT PRIMARY KEY NOT NULL,
  github_id TEXT NOT NULL UNIQUE,
  created_at INTEGER NOT NULL
) STRICT;
CREATE TABLE browser_sessions (
  digest TEXT PRIMARY KEY NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  expires_at INTEGER NOT NULL
) STRICT;
CREATE INDEX sessions_by_expiry ON browser_sessions(expires_at);

CREATE TABLE oauth_flows (
  state_digest TEXT PRIMARY KEY NOT NULL,
  verifier TEXT NOT NULL,
  user_code TEXT,
  expires_at INTEGER NOT NULL
) STRICT;

CREATE TABLE pairing (
  code_digest TEXT PRIMARY KEY NOT NULL,
  user_code TEXT UNIQUE NOT NULL,
  id TEXT UNIQUE NOT NULL,
  name TEXT NOT NULL,
  os TEXT NOT NULL,
  persistent INTEGER NOT NULL CHECK (persistent IN (0, 1)),
  approved_by TEXT REFERENCES accounts(id),
  denied INTEGER NOT NULL DEFAULT 0,
  next_poll INTEGER NOT NULL DEFAULT 0,
  expires_at INTEGER NOT NULL
) STRICT;
CREATE INDEX pairing_by_expiry ON pairing(expires_at);

CREATE TABLE devices (
  id TEXT PRIMARY KEY NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  token_digest TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  os TEXT NOT NULL,
  persistent INTEGER NOT NULL,
  ceiling TEXT NOT NULL,
  enrolled_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  revoked_at INTEGER
) STRICT;
CREATE INDEX devices_by_owner ON devices(account_id, revoked_at, expires_at);

CREATE TABLE requests (
  bucket TEXT PRIMARY KEY NOT NULL,
  n INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
) STRICT;
CREATE INDEX requests_by_expiry ON requests(expires_at);
