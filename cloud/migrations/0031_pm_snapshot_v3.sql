-- v3 fences older PM writers when an approval decision may be unresolved.
CREATE TABLE pm_console_snapshots_v3 (
  desk TEXT PRIMARY KEY,
  version INTEGER NOT NULL CHECK(version=3),
  revision INTEGER NOT NULL,
  payload TEXT NOT NULL,
  legacy_revision INTEGER NOT NULL
) STRICT;

CREATE TRIGGER pm_snapshot_v3_blocks_v1_insert BEFORE INSERT ON pm_console_snapshots
WHEN EXISTS (SELECT 1 FROM pm_console_snapshots_v3 WHERE desk=NEW.desk)
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_v3'); END;
CREATE TRIGGER pm_snapshot_v3_blocks_v1_update BEFORE UPDATE ON pm_console_snapshots
WHEN EXISTS (SELECT 1 FROM pm_console_snapshots_v3 WHERE desk IN (OLD.desk, NEW.desk))
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_v3'); END;
CREATE TRIGGER pm_snapshot_v3_blocks_v1_delete BEFORE DELETE ON pm_console_snapshots
WHEN EXISTS (SELECT 1 FROM pm_console_snapshots_v3 WHERE desk=OLD.desk)
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_v3'); END;
CREATE TRIGGER pm_snapshot_v3_blocks_v2_insert BEFORE INSERT ON pm_console_snapshots_v2
WHEN EXISTS (SELECT 1 FROM pm_console_snapshots_v3 WHERE desk=NEW.desk)
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_v3'); END;
CREATE TRIGGER pm_snapshot_v3_blocks_v2_update BEFORE UPDATE ON pm_console_snapshots_v2
WHEN EXISTS (SELECT 1 FROM pm_console_snapshots_v3 WHERE desk IN (OLD.desk, NEW.desk))
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_v3'); END;
CREATE TRIGGER pm_snapshot_v3_blocks_v2_delete BEFORE DELETE ON pm_console_snapshots_v2
WHEN EXISTS (SELECT 1 FROM pm_console_snapshots_v3 WHERE desk=OLD.desk)
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_v3'); END;

-- Check the immediately preceding snapshot or the current v3 revision in the
-- same D1 batch as the history update. A stale writer cannot overwrite it.
CREATE TRIGGER pm_snapshot_v3_checks_revision BEFORE INSERT ON pm_console_snapshots_v3
WHEN COALESCE(
  (SELECT revision FROM pm_console_snapshots_v3 WHERE desk=NEW.desk),
  (SELECT revision FROM pm_console_snapshots_v2 WHERE desk=NEW.desk),
  (SELECT revision FROM pm_console_snapshots WHERE desk=NEW.desk),
  0
) <> NEW.legacy_revision
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_stale'); END;

CREATE TRIGGER pm_snapshot_v3_checks_update BEFORE UPDATE ON pm_console_snapshots_v3
WHEN NEW.desk <> OLD.desk OR NEW.legacy_revision <> OLD.revision
BEGIN SELECT RAISE(ABORT, 'pm_snapshot_stale'); END;
