-- v2 uses a separate table: an older Worker must never overwrite a v2 desk.
CREATE TABLE pm_console_snapshots_v2 (
  desk TEXT PRIMARY KEY,
  version INTEGER NOT NULL CHECK(version=2),
  revision INTEGER NOT NULL,
  payload TEXT NOT NULL,
  legacy_revision INTEGER NOT NULL
) STRICT;
CREATE TRIGGER pm_snapshot_v2_blocks_legacy_insert
BEFORE INSERT ON pm_console_snapshots
WHEN EXISTS (SELECT 1 FROM pm_console_snapshots_v2 WHERE desk=NEW.desk)
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_v2'); END;
CREATE TRIGGER pm_snapshot_v2_blocks_legacy_update
BEFORE UPDATE ON pm_console_snapshots
WHEN EXISTS (SELECT 1 FROM pm_console_snapshots_v2 WHERE desk=NEW.desk)
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_v2'); END;
CREATE TRIGGER pm_snapshot_v2_blocks_legacy_delete
BEFORE DELETE ON pm_console_snapshots
WHEN EXISTS (SELECT 1 FROM pm_console_snapshots_v2 WHERE desk=OLD.desk)
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_v2'); END;
-- Fence an old writer that committed between the new reader and its first v2 write.
CREATE TRIGGER pm_snapshot_v2_checks_legacy_revision
BEFORE INSERT ON pm_console_snapshots_v2
WHEN NOT EXISTS (SELECT 1 FROM pm_console_snapshots_v2 WHERE desk=NEW.desk)
 AND EXISTS (SELECT 1 FROM pm_console_snapshots WHERE desk=NEW.desk AND revision<>NEW.legacy_revision)
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_stale'); END;
CREATE TRIGGER pm_snapshot_v2_checks_current_revision
BEFORE INSERT ON pm_console_snapshots_v2
WHEN EXISTS (SELECT 1 FROM pm_console_snapshots_v2 WHERE desk=NEW.desk AND revision<>NEW.legacy_revision)
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_stale'); END;
