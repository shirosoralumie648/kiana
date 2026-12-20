-- Reservations are counted at admission time. Keep metering independent of
-- request bodies, prompt text, API keys and completion content.
CREATE TABLE model_requests (
  id TEXT PRIMARY KEY NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  model TEXT NOT NULL,
  started_ms INTEGER NOT NULL,
  status INTEGER NOT NULL DEFAULT 0,
  input_tokens INTEGER CHECK(input_tokens >= 0),
  output_tokens INTEGER CHECK(output_tokens >= 0)
) STRICT;
CREATE INDEX model_requests_by_user ON model_requests(account_id, started_ms);
CREATE INDEX model_requests_expiry ON model_requests(started_ms);
