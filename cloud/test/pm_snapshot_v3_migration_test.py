"""Version three must fence old writers and reject stale snapshots."""
import sqlite3
import unittest
from pathlib import Path


class SnapshotV3MigrationTests(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.db.executescript("""
            CREATE TABLE pm_console_snapshots (
                desk TEXT PRIMARY KEY, version INTEGER, revision INTEGER, payload TEXT
            );
            CREATE TABLE pm_console_snapshots_v2 (
                desk TEXT PRIMARY KEY, version INTEGER, revision INTEGER, payload TEXT,
                legacy_revision INTEGER
            );
        """)
        sql = Path(__file__).resolve().parents[1] / "migrations/0031_pm_snapshot_v3.sql"
        self.db.executescript(sql.read_text())

    def tearDown(self):
        self.db.close()

    def test_old_writers_are_fenced_and_other_desks_remain_writable(self):
        self.db.execute("INSERT INTO pm_console_snapshots VALUES ('a',1,4,'{}')")
        self.db.execute("INSERT INTO pm_console_snapshots_v3 VALUES ('a',3,5,'{}',4)")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE pm_console_snapshots SET revision=6 WHERE desk='a'")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO pm_console_snapshots_v2 VALUES ('a',2,6,'{}',4)")
        self.db.execute("INSERT INTO pm_console_snapshots VALUES ('b',1,1,'{}')")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE pm_console_snapshots SET desk='c' WHERE desk='a'")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("DELETE FROM pm_console_snapshots WHERE desk='a'")

    def test_stale_first_write_and_stale_v3_update_fail(self):
        self.db.execute("INSERT INTO pm_console_snapshots_v2 VALUES ('a',2,8,'{}',7)")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO pm_console_snapshots_v3 VALUES ('a',3,8,'{}',7)")
        self.db.execute("INSERT INTO pm_console_snapshots_v3 VALUES ('a',3,9,'{}',8)")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE pm_console_snapshots_v2 SET revision=9 WHERE desk='a'")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("DELETE FROM pm_console_snapshots_v2 WHERE desk='a'")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE pm_console_snapshots_v3 SET revision=10 WHERE desk='a'")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("""INSERT INTO pm_console_snapshots_v3 VALUES ('a',3,10,'{}',8)
                ON CONFLICT(desk) DO UPDATE SET revision=excluded.revision,
                legacy_revision=excluded.legacy_revision""")
        self.db.execute("""INSERT INTO pm_console_snapshots_v3 VALUES ('a',3,10,'{}',9)
            ON CONFLICT(desk) DO UPDATE SET revision=excluded.revision,
                legacy_revision=excluded.legacy_revision""")


if __name__ == "__main__":
    unittest.main()
