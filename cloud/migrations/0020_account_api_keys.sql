-- Public IDs never authorize a request. The only stored credential material is
-- the digest and a short, non-secret display prefix.
CREATE TABLE account_api_keys (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    token_digest TEXT NOT NULL UNIQUE,
    prefix TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    daily_limit INTEGER CHECK (daily_limit IS NULL OR daily_limit > 0),
    models TEXT NOT NULL CHECK (json_valid(models) AND json_type(models)='array'),
    usage_read INTEGER NOT NULL CHECK (usage_read IN (0,1)),
    disabled_at INTEGER,
    successor TEXT,
    predecessor TEXT,
    previous_until INTEGER,
    last_used_at INTEGER
) STRICT;
CREATE INDEX account_api_keys_owner ON account_api_keys(account_id,created_at DESC);
CREATE UNIQUE INDEX account_api_keys_rotation ON account_api_keys(account_id,predecessor)
    WHERE predecessor IS NOT NULL;

ALTER TABLE model_requests ADD COLUMN api_key_id TEXT;
CREATE INDEX model_requests_key ON model_requests(account_id,api_key_id,started_ms)
    WHERE api_key_id IS NOT NULL;

-- Both the successor and the overlap deadline become visible in one commit.
CREATE TRIGGER account_api_key_create AFTER INSERT ON account_api_keys
BEGIN
    UPDATE account_api_keys SET successor=NEW.id,
        expires_at=min(expires_at,NEW.previous_until)
        WHERE account_id=NEW.account_id AND id=NEW.predecessor;
    INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
        VALUES(NEW.account_id,NEW.created_at,
          CASE WHEN NEW.predecessor IS NULL THEN 'api_key_created' ELSE 'api_key_rotated' END,NEW.id);
END;

CREATE TRIGGER account_api_key_disable AFTER UPDATE OF disabled_at ON account_api_keys
WHEN OLD.disabled_at IS NULL AND NEW.disabled_at IS NOT NULL
BEGIN
    INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
        VALUES(NEW.account_id,NEW.disabled_at,'api_key_disabled',NEW.id);
END;

CREATE TRIGGER account_api_key_delete AFTER DELETE ON account_api_keys
WHEN EXISTS (SELECT 1 FROM accounts WHERE id=OLD.account_id)
BEGIN
    INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
        VALUES(OLD.account_id,CAST(strftime('%s','now') AS INTEGER)*1000,'api_key_deleted',OLD.id);
END;

CREATE TRIGGER account_api_key_used AFTER INSERT ON model_requests
WHEN NEW.admitted=1 AND NEW.api_key_id IS NOT NULL
BEGIN
    UPDATE account_api_keys SET last_used_at=max(coalesce(last_used_at,0),NEW.started_ms)
      WHERE account_id=NEW.account_id AND id=NEW.api_key_id;
END;
