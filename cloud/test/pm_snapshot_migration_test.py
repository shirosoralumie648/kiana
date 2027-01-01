"""SQLite-level rolling-version regression for account PM snapshots."""
from pathlib import Path
import sqlite3
import unittest

CLOUD = Path(__file__).resolve().parents[1]


class SnapshotMigration(unittest.TestCase):
    def test_v1_survives_and_old_writer_is_fenced_per_desk(self):
        db = sqlite3.connect(":memory:")
        db.executescript((CLOUD / "migrations/0015_pm_archive.sql").read_text())
        db.execute("INSERT INTO pm_console_snapshots VALUES (?,?,?,?)", ("a", 1, 4, "legacy"))
        db.executescript((CLOUD / "migrations/0030_pm_snapshot_v2.sql").read_text())
        self.assertEqual(db.execute("SELECT payload FROM pm_console_snapshots").fetchone(), ("legacy",))
        db.execute("INSERT INTO pm_console_snapshots_v2 VALUES (?,?,?,?,?)", ("a", 2, 5, "new", 4))
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("INSERT INTO pm_console_snapshots_v2 VALUES ('a',2,6,'stale v2',4) "
                       "ON CONFLICT(desk) DO UPDATE SET payload=excluded.payload")
        db.execute("INSERT INTO pm_console_snapshots_v2 VALUES ('a',2,6,'later',5) "
                   "ON CONFLICT(desk) DO UPDATE SET revision=excluded.revision,payload=excluded.payload")
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("UPDATE pm_console_snapshots SET payload='stale' WHERE desk='a'")
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("INSERT INTO pm_console_snapshots VALUES ('a',1,6,'stale') "
                       "ON CONFLICT(desk) DO UPDATE SET payload=excluded.payload")
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("DELETE FROM pm_console_snapshots WHERE desk='a'")
        db.execute("INSERT INTO pm_console_snapshots VALUES ('b',1,2,'old writer won')")
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("INSERT INTO pm_console_snapshots_v2 VALUES ('b',2,2,'stale',1)")
        # New accounts also get a v1 sentinel so an old account deletion fails.
        db.execute("INSERT INTO pm_console_snapshots VALUES ('c',1,0,'{}')")
        db.execute("INSERT INTO pm_console_snapshots_v2 VALUES ('c',2,1,'{}',0)")
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("DELETE FROM pm_console_snapshots WHERE desk='c'")
        db.execute("DELETE FROM pm_console_snapshots_v2 WHERE desk='c'")
        db.execute("DELETE FROM pm_console_snapshots WHERE desk='c'")
        self.assertEqual(db.execute("SELECT payload FROM pm_console_snapshots_v2 WHERE desk='a'").fetchone(), ("later",))


class SnapshotV4Migration(unittest.TestCase):
    def test_older_writers_and_stale_v4_writers_are_fenced(self):
        db = sqlite3.connect(":memory:")
        for name in ("0015_pm_archive.sql", "0030_pm_snapshot_v2.sql", "0031_pm_snapshot_v3.sql", "0033_pm_snapshot_v4.sql"):
            db.executescript((CLOUD / "migrations" / name).read_text())
        db.execute("INSERT INTO pm_console_snapshots VALUES ('a',1,4,'v1')")
        db.execute("INSERT INTO pm_console_snapshots_v3 VALUES ('a',3,5,'v3',4)")
        db.execute("INSERT INTO pm_console_snapshots_v4 VALUES ('a',4,6,'v4',5)")
        self.assertEqual(db.execute("SELECT payload FROM pm_console_snapshots_v3 WHERE desk='a'").fetchone(), ("v3",))
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("UPDATE pm_console_snapshots_v3 SET payload='stale' WHERE desk='a'")
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("DELETE FROM pm_console_snapshots_v3 WHERE desk='a'")
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("INSERT INTO pm_console_snapshots_v4 VALUES ('a',4,7,'stale',5) ON CONFLICT(desk) DO UPDATE SET payload=excluded.payload")
        db.execute("INSERT INTO pm_console_snapshots_v4 VALUES ('a',4,7,'new',6) ON CONFLICT(desk) DO UPDATE SET revision=excluded.revision,payload=excluded.payload,legacy_revision=excluded.legacy_revision")
        self.assertEqual(db.execute("SELECT payload FROM pm_console_snapshots_v4 WHERE desk='a'").fetchone(), ("new",))


if __name__ == "__main__":
    unittest.main()
