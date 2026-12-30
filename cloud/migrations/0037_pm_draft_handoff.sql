-- Explicit, session-bound handoffs; text is deleted on revocation or expiry.
CREATE TABLE pm_draft_handoffs (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  source TEXT NOT NULL,
  target TEXT NOT NULL,
  text TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  state TEXT NOT NULL CHECK(state IN ('offered','claimed','sending','sent','revoked')),
  request_id TEXT
) STRICT;
CREATE INDEX pm_draft_handoffs_owner ON pm_draft_handoffs(account_id, source, target);
CREATE INDEX pm_draft_handoffs_expiry ON pm_draft_handoffs(expires_at);

-- A message started before an offer must be resolved before that offer can be
-- created, even when another tab shares the same browser session.
CREATE TABLE pm_draft_session_submissions (
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  session TEXT NOT NULL,
  request_id TEXT NOT NULL,
  PRIMARY KEY(account_id, session, request_id)
) STRICT;
