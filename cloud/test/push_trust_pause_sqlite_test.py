"""Offline tests for atomic fresh browser trust; no push endpoints are contacted."""

import os
import pathlib
import re
import sqlite3
import tempfile
import threading
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
MIGRATIONS = pathlib.Path(os.environ.get("KIANA_MIGRATIONS_DIR", ROOT / "migrations"))
SOURCE = (ROOT / "src/service/push/device.rs").read_text()
SQL = re.search(
    r'"(INSERT INTO pm_push_device\s*\(session_digest,id,account_id,desk,name,platform,endpoint,created_at,last_used_at,expires_at\).*?RETURNING session_digest)"',
    SOURCE,
    re.S,
).group(1)


def database(path=":memory:"):
    db = sqlite3.connect(path, timeout=5)
    db.execute("PRAGMA foreign_keys=ON")
    for migration in sorted(MIGRATIONS.glob("*.sql")):
        db.executescript(migration.read_text())
    return db


def fixture(db):
    db.executemany("INSERT INTO accounts(id,github_id,created_at) VALUES(?,?,1)", [("a", "gha"), ("b", "ghb")])
    db.executemany(
        "INSERT INTO browser_sessions(digest,account_id,expires_at) VALUES(?,?,?)",
        [("sa", "a", 1000), ("sa2", "a", 1000), ("sb", "b", 1000)],
    )
    db.commit()


def args(sid="new", device="id", account="a", endpoint="https://example.invalid/new", session="sa", now=100):
    return (sid, device, account, "desk", "browser", "desktop", endpoint, now, 900, session)


class TrustTest(unittest.TestCase):
    def setUp(self):
        self.db = database()
        fixture(self.db)

    def tearDown(self):
        self.db.close()

    def test_legacy_rejected_without_touching_backlog(self):
        db = self.db
        db.execute(
            "INSERT INTO pm_push(session_digest,desk,endpoint,expires_at,pause_until,paused_items,inflight_id) VALUES('sa','desk','https://example.invalid/old',1000,800,'[{\"kind\":\"review\",\"ticketId\":\"x\"}]','claim')"
        )
        db.execute("INSERT INTO model_quota_push(session_digest,opted_at,pending) VALUES('sa',1,1)")
        before = db.execute("SELECT * FROM pm_push WHERE session_digest='sa'").fetchone()
        self.assertEqual(db.execute(SQL, args()).fetchall(), [])
        self.assertEqual(db.execute("SELECT * FROM pm_push WHERE session_digest='sa'").fetchone(), before)
        self.assertEqual(db.execute("SELECT pending FROM model_quota_push WHERE session_digest='sa'").fetchone(), (1,))
        self.assertEqual(db.execute("SELECT count(*) FROM pm_push_device").fetchone(), (0,))

    def test_endpoint_collision_and_identity_never_transfer(self):
        db = self.db
        db.execute(
            "INSERT INTO pm_push(session_digest,desk,endpoint,expires_at,pause_until) VALUES('sb','other','https://example.invalid/occupied',1000,700)"
        )
        self.assertEqual(db.execute(SQL, args(endpoint="https://example.invalid/occupied")).fetchall(), [])
        self.assertEqual(db.execute(SQL, args(session="sb", account="a")).fetchall(), [])
        self.assertEqual(db.execute("SELECT pause_until FROM pm_push WHERE session_digest='sb'").fetchone(), (700,))
        self.assertEqual(db.execute(SQL, args()).fetchall(), [("new",)])
        self.assertEqual(db.execute(SQL, args(sid="other", device="other", session="sa2")).fetchall(), [])
        self.assertEqual(db.execute("SELECT count(*) FROM pm_push_device").fetchone(), (1,))

    def test_capacity_and_expired_or_disabled_session(self):
        db = self.db
        self.assertEqual(db.execute(SQL, args(now=1000)).fetchall(), [])
        db.execute("INSERT INTO admin_account_controls(account_id,disabled) VALUES('a',1)")
        self.assertEqual(db.execute(SQL, args()).fetchall(), [])
        db.execute("DELETE FROM admin_account_controls WHERE account_id='a'")
        db.execute("INSERT INTO browser_sessions(digest,account_id,expires_at) VALUES('sa','a',1000)")
        for i in range(8):
            db.execute(SQL, args(sid=f"n{i}", device=f"i{i}", endpoint=f"https://example.invalid/{i}"))
        self.assertEqual(db.execute(SQL, args()).fetchall(), [])
        self.assertEqual(db.execute("SELECT count(*) FROM pm_push_device").fetchone(), (8,))

    def test_concurrent_same_endpoint_has_one_winner(self):
        with tempfile.TemporaryDirectory(prefix="kiana-trust-") as tmp:
            path = str(pathlib.Path(tmp) / "db.sqlite")
            db = database(path)
            fixture(db)
            db.close()
            barrier = threading.Barrier(2)
            results = []

            def insert(i):
                conn = sqlite3.connect(path, timeout=5)
                try:
                    barrier.wait()
                    rows = conn.execute(SQL, args(sid=f"sid{i}", device=f"id{i}", session=("sa", "sa2")[i])).fetchall()
                    conn.commit()
                    results.append(len(rows))
                finally:
                    conn.close()

            threads = [threading.Thread(target=insert, args=(i,)) for i in range(2)]
            for thread in threads:
                thread.start()
            for thread in threads:
                thread.join()
            self.assertEqual(sorted(results), [0, 1])
            conn = sqlite3.connect(path)
            self.assertEqual(conn.execute("SELECT count(*) FROM pm_push_device").fetchone(), (1,))
            conn.close()


if __name__ == "__main__":
    unittest.main()
