-- The approval journal stores only the admitted decision and a bounded tool
-- name. It excludes approval arguments, output, directory paths and credentials.
CREATE TABLE pm_console_approval_decisions (
    desk TEXT NOT NULL,
    task_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    decided_at INTEGER NOT NULL,
    actor_kind TEXT NOT NULL CHECK(actor_kind IN ('browser','device','executor')),
    actor_device TEXT,
    executor_device TEXT,
    tool TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK(outcome IN ('once','ticket','deny','closed')),
    PRIMARY KEY(desk,task_id,request_id)
) STRICT;
