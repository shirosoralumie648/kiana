-- In the cloud, one Durable Object serializes all changes to this scoped
-- snapshot and its searchable rows. The legacy object value is the migration input.
CREATE TABLE pm_console_snapshots (
  desk TEXT PRIMARY KEY,
  version INTEGER NOT NULL CHECK(version=1),
  revision INTEGER NOT NULL,
  payload TEXT NOT NULL
) STRICT;

CREATE TABLE pm_console_messages (
  seq INTEGER PRIMARY KEY,
  desk TEXT NOT NULL,
  revision INTEGER NOT NULL,
  position INTEGER NOT NULL,
  at INTEGER NOT NULL,
  role TEXT NOT NULL,
  text TEXT NOT NULL,
  task_id TEXT,
  UNIQUE(desk,revision,position)
) STRICT;
CREATE INDEX pm_messages_by_desk ON pm_console_messages(desk,seq DESC);

CREATE TABLE pm_console_tickets (
  desk TEXT NOT NULL,
  task_id TEXT NOT NULL,
  updated INTEGER NOT NULL,
  project TEXT,
  device TEXT,
  state TEXT NOT NULL,
  objective TEXT NOT NULL,
  payload TEXT NOT NULL,
  PRIMARY KEY(desk,task_id)
) STRICT;
CREATE INDEX pm_tickets_by_desk ON pm_console_tickets(desk,updated DESC,task_id DESC);

CREATE TABLE pm_console_plans (
  desk TEXT NOT NULL,
  request_id TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('planning','stopped','completed')),
  updated INTEGER NOT NULL,
  PRIMARY KEY(desk,request_id)
) STRICT;
