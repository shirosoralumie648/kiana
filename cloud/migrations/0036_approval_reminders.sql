-- One reminder per exact approval instance, independent of push preferences.
CREATE TABLE pm_approval_reminders (
  desk TEXT NOT NULL,
  task_id TEXT NOT NULL,
  request_id TEXT NOT NULL,
  instance_id TEXT NOT NULL,
  due_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  revision TEXT NOT NULL,
  claim_id TEXT,
  claim_until INTEGER,
  PRIMARY KEY (desk, task_id, request_id, instance_id)
) STRICT;
