CREATE TABLE pm_console_timeline (
  ordinal INTEGER PRIMARY KEY,
  desk TEXT NOT NULL,
  task_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  at INTEGER NOT NULL,
  kind TEXT NOT NULL,
  device TEXT,
  detail TEXT,
  UNIQUE(desk,task_id,revision,kind)
) STRICT;
CREATE INDEX pm_timeline_by_ticket ON pm_console_timeline(desk,task_id,ordinal);
CREATE TABLE pm_console_redispatch (
  desk TEXT NOT NULL,
  parent_id TEXT NOT NULL,
  child_id TEXT NOT NULL,
  PRIMARY KEY(desk,child_id)
) STRICT;

ALTER TABLE pm_push ADD COLUMN ticket_hint TEXT;
