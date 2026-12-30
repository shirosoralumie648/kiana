-- A digest's transport outcome is distinct from browser display/ACK.  Rows
-- bind the endpoint and are rechecked against the live subscription before send.
ALTER TABLE pm_push ADD COLUMN digest_capture TEXT;
ALTER TABLE pm_push ADD COLUMN digest_capture_scope TEXT NOT NULL DEFAULT '{}';
ALTER TABLE pm_push ADD COLUMN digest_capture_due INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push ADD COLUMN digest_release_scope TEXT NOT NULL DEFAULT '{}';
ALTER TABLE pm_push_device ADD COLUMN digest_capture TEXT;
ALTER TABLE pm_push_device ADD COLUMN digest_capture_scope TEXT NOT NULL DEFAULT '{}';
ALTER TABLE pm_push_device ADD COLUMN digest_capture_due INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push_device ADD COLUMN digest_release_scope TEXT NOT NULL DEFAULT '{}';
CREATE TABLE pm_push_digest_transport (
  id TEXT PRIMARY KEY,
  trusted INTEGER NOT NULL CHECK (trusted IN (0,1)),
  session_digest TEXT NOT NULL,
  desk TEXT NOT NULL,
  endpoint TEXT NOT NULL,
  scope TEXT NOT NULL CHECK (json_valid(scope)),
  remaining TEXT NOT NULL CHECK (json_valid(remaining)),
  due_at INTEGER NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('held','queued','unknown','accepted','pending_ack','acknowledged','rejected','exhausted','invalid')),
  provider_result TEXT NOT NULL DEFAULT 'unattempted'
    CHECK (provider_result IN ('unattempted','inflight','unknown','accepted','queued','invalid','exhausted','rejected')),
  ack_started INTEGER NOT NULL DEFAULT 0 CHECK (ack_started IN (0,1)),
  attempt INTEGER NOT NULL DEFAULT 0 CHECK (attempt >= 0),
  next_at INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX pm_push_digest_due ON pm_push_digest_transport(desk,state,next_at);
CREATE INDEX pm_push_digest_subscription ON pm_push_digest_transport(trusted,session_digest);
CREATE TRIGGER pm_push_digest_capture AFTER UPDATE OF digest_capture ON pm_push
WHEN NEW.digest_capture IS NOT NULL AND NEW.digest_capture IS NOT OLD.digest_capture
BEGIN
  INSERT INTO pm_push_digest_transport(id,trusted,session_digest,desk,endpoint,scope,remaining,due_at,state,next_at,updated_at)
  VALUES(NEW.digest_capture,0,OLD.session_digest,OLD.desk,OLD.endpoint,NEW.digest_capture_scope,NEW.digest_capture_scope,NEW.digest_capture_due,'queued',CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)+30000,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER));
END;
CREATE TRIGGER pm_push_device_digest_capture AFTER UPDATE OF digest_capture ON pm_push_device
WHEN NEW.digest_capture IS NOT NULL AND NEW.digest_capture IS NOT OLD.digest_capture
BEGIN
  INSERT INTO pm_push_digest_transport(id,trusted,session_digest,desk,endpoint,scope,remaining,due_at,state,next_at,updated_at)
  VALUES(NEW.digest_capture,1,OLD.session_digest,OLD.desk,OLD.endpoint,NEW.digest_capture_scope,NEW.digest_capture_scope,NEW.digest_capture_due,'queued',CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)+30000,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER));
END;
CREATE TRIGGER pm_push_digest_delete AFTER DELETE ON pm_push BEGIN
  DELETE FROM pm_push_digest_transport WHERE trusted=0 AND session_digest=OLD.session_digest;
END;
CREATE TRIGGER pm_push_device_digest_delete AFTER DELETE ON pm_push_device BEGIN
  DELETE FROM pm_push_digest_transport WHERE trusted=1 AND session_digest=OLD.session_digest;
END;
CREATE TRIGGER pm_push_digest_endpoint AFTER UPDATE OF endpoint ON pm_push WHEN OLD.endpoint<>NEW.endpoint BEGIN
  DELETE FROM pm_push_digest_transport WHERE trusted=0 AND session_digest=OLD.session_digest;
END;
CREATE TRIGGER pm_push_device_digest_endpoint AFTER UPDATE OF endpoint ON pm_push_device WHEN OLD.endpoint<>NEW.endpoint BEGIN
  DELETE FROM pm_push_digest_transport WHERE trusted=1 AND session_digest=OLD.session_digest;
END;
CREATE TABLE pm_push_transport_lock (
  trusted INTEGER NOT NULL CHECK (trusted IN (0,1)),
  session_digest TEXT NOT NULL,
  token TEXT NOT NULL,
  until_at INTEGER NOT NULL,
  PRIMARY KEY(trusted,session_digest)
) STRICT;

-- Renewing an already expired subscription does not revive its old batches.
CREATE TRIGGER pm_push_digest_expired AFTER UPDATE OF expires_at ON pm_push
WHEN OLD.expires_at<=CAST((julianday('now')-2440587.5)*86400000 AS INTEGER) BEGIN
  DELETE FROM pm_push_digest_transport WHERE trusted=0 AND session_digest=OLD.session_digest;
END;
CREATE TRIGGER pm_push_device_digest_expired AFTER UPDATE OF expires_at ON pm_push_device
WHEN OLD.expires_at<=CAST((julianday('now')-2440587.5)*86400000 AS INTEGER) BEGIN
  DELETE FROM pm_push_digest_transport WHERE trusted=1 AND session_digest=OLD.session_digest;
END;
CREATE TRIGGER pm_push_transport_lock_delete AFTER DELETE ON pm_push BEGIN
  DELETE FROM pm_push_transport_lock WHERE trusted=0 AND session_digest=OLD.session_digest;
END;
CREATE TRIGGER pm_push_device_transport_lock_delete AFTER DELETE ON pm_push_device BEGIN
  DELETE FROM pm_push_transport_lock WHERE trusted=1 AND session_digest=OLD.session_digest;
END;

-- A paused digest is frozen at its own deadline, before pause_due is merged.
CREATE TRIGGER pm_push_digest_hold AFTER UPDATE OF pause_due ON pm_push
WHEN OLD.pause_recover=1 AND OLD.due_at IS NOT NULL AND NEW.due_at IS NULL AND OLD.pending<>'{}' BEGIN
  INSERT INTO pm_push_digest_transport(id,trusted,session_digest,desk,endpoint,scope,remaining,due_at,state,next_at,updated_at)
  VALUES(lower(hex(randomblob(16))),0,OLD.session_digest,OLD.desk,OLD.endpoint,OLD.pending,OLD.pending,OLD.due_at,'held',0,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER));
END;
CREATE TRIGGER pm_push_device_digest_hold AFTER UPDATE OF pause_due ON pm_push_device
WHEN OLD.pause_recover=1 AND OLD.due_at IS NOT NULL AND NEW.due_at IS NULL AND OLD.pending<>'{}' BEGIN
  INSERT INTO pm_push_digest_transport(id,trusted,session_digest,desk,endpoint,scope,remaining,due_at,state,next_at,updated_at)
  VALUES(lower(hex(randomblob(16))),1,OLD.session_digest,OLD.desk,OLD.endpoint,OLD.pending,OLD.pending,OLD.due_at,'held',0,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER));
END;
-- Releasing the summary and its held batches happens in one SQLite statement.
CREATE TRIGGER pm_push_digest_release AFTER UPDATE OF pause_due ON pm_push
WHEN OLD.pause_due<>'{}' AND NEW.pause_due='{}' AND NEW.pause_due_retry_at=0 BEGIN
  UPDATE pm_push_digest_transport SET state=CASE WHEN EXISTS(SELECT 1 FROM json_each(remaining) j JOIN json_each(NEW.digest_release_scope) s ON s.value=j.value) THEN 'queued' ELSE 'invalid' END,
    remaining=(SELECT json_group_object(j.key,j.value) FROM json_each(remaining) j WHERE EXISTS (SELECT 1 FROM json_each(NEW.digest_release_scope) s WHERE s.value=j.value)),
    next_at=CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)+30000,updated_at=CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)
  WHERE trusted=0 AND session_digest=NEW.session_digest AND desk=NEW.desk AND state='held';
END;
CREATE TRIGGER pm_push_device_digest_release AFTER UPDATE OF pause_due ON pm_push_device
WHEN OLD.pause_due<>'{}' AND NEW.pause_due='{}' AND NEW.pause_due_retry_at=0 BEGIN
  UPDATE pm_push_digest_transport SET state=CASE WHEN EXISTS(SELECT 1 FROM json_each(remaining) j JOIN json_each(NEW.digest_release_scope) s ON s.value=j.value) THEN 'queued' ELSE 'invalid' END,
    remaining=(SELECT json_group_object(j.key,j.value) FROM json_each(remaining) j WHERE EXISTS (SELECT 1 FROM json_each(NEW.digest_release_scope) s WHERE s.value=j.value)),
    next_at=CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)+30000,updated_at=CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)
  WHERE trusted=1 AND session_digest=NEW.session_digest AND desk=NEW.desk AND state='held';
END;
