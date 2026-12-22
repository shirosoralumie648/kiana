"""Account security migration, checked only against an in-memory SQLite fixture."""
from pathlib import Path
import re
import sqlite3
import unittest

CLOUD = Path(__file__).resolve().parents[1]


def setup():
    db = sqlite3.connect(":memory:")
    db.execute("PRAGMA foreign_keys=ON")
    for migration in sorted((CLOUD / "migrations").glob("*.sql")):
        db.executescript(migration.read_text())
    db.execute("INSERT INTO accounts VALUES('one','12',0),('two','13',0)")
    for account, display in [("one", "first"), ("one", "second"), ("two", "private")]:
        db.execute(
            """INSERT INTO browser_sessions
            (account_id,id,digest,expires_at,created_at,last_used_at,absolute_at,browser,os)
            VALUES (?,?,?,20000,1,1,21000,'Firefox','Linux')""",
            (account, display, f"{display}-secret"),
        )
    return db


def sql(path, prefix):
    source = (CLOUD / "src/service" / path).read_text()
    return re.search(r'"(' + re.escape(prefix) + r'[^"]+)"', source).group(1)


class AccountSecurity(unittest.TestCase):
    def test_revoke_owner_scope_and_push_cascade(self):
        db = setup()
        db.execute("INSERT INTO pm_push(session_digest,desk,endpoint,expires_at) VALUES ('second-secret','fixture','private-endpoint',20000)")
        revoke = sql("account.rs", "DELETE FROM browser_sessions WHERE")
        self.assertEqual(db.execute(revoke, ("one", "first-secret", "private")).fetchall(), [])
        self.assertEqual(db.execute(revoke, ("one", "first-secret", "second")).fetchall(), [("second-secret",)])
        self.assertFalse(db.execute("SELECT 1 FROM pm_push").fetchall())
        self.assertTrue(db.execute("SELECT 1 FROM browser_sessions WHERE digest='private-secret'").fetchone())
        renew = sql("auth.rs", "UPDATE browser_sessions SET")
        db.execute(renew, ("second-secret", 10, 10000))
        self.assertFalse(db.execute("SELECT 1 FROM browser_sessions WHERE digest='second-secret'").fetchone())

    def test_idle_refresh_caps_absolute_without_resetting_login(self):
        db = setup()
        renew = sql("auth.rs", "UPDATE browser_sessions SET")
        db.execute(renew, ("first-secret", 10, 100000))
        row = db.execute("SELECT expires_at,created_at,last_used_at FROM browser_sessions WHERE digest='first-secret'").fetchone()
        self.assertEqual(row, (21000, 1, 10))
        recent = sql("auth.rs", "SELECT 1 AS present FROM browser_sessions\n       WHERE digest=?1 AND account_id")
        self.assertIsNotNone(db.execute(recent, ("first-secret", "one", 5000, 0)).fetchone())
        self.assertIsNone(db.execute(recent, ("first-secret", "one", 5000, 2)).fetchone())

    def test_cleanup_fences_sessions_and_removes_security_log(self):
        db = setup()
        db.execute("INSERT INTO account_deletions VALUES('one',1,100,100)")
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("INSERT INTO browser_sessions(digest,account_id,expires_at) VALUES('late','one',30000)")
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute("INSERT INTO backup_upload_leases(object_key,account_id,started_ms) VALUES('late','one',30000)")
        db.execute("DELETE FROM accounts WHERE id='one'")
        self.assertFalse(db.execute("SELECT 1 FROM account_security_events WHERE account_id='one'").fetchone())
        self.assertEqual(db.execute("SELECT count(*) FROM browser_sessions").fetchone(), (1,))
        db.execute("INSERT INTO accounts VALUES('new','12',999)")
        self.assertFalse(db.execute("SELECT 1 FROM browser_sessions WHERE account_id='new'").fetchone())
        self.assertFalse(db.execute("SELECT 1 FROM account_security_events WHERE account_id='new'").fetchone())


if __name__ == "__main__":
    unittest.main()
