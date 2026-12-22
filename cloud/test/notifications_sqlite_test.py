"""Exercise the real notification migration with synthetic accounts only."""
import sqlite3
import unittest
from pathlib import Path

MIGRATIONS = Path(__file__).resolve().parents[1] / "migrations"


class NoticeSchemaTest(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.db.execute("PRAGMA foreign_keys=ON")
        for migration in sorted(MIGRATIONS.glob("*.sql")):
            self.db.executescript(migration.read_text())
        self.db.execute("INSERT INTO accounts VALUES ('owner','123',1)")
        self.addCleanup(self.db.close)

    def test_source_trigger_grouping_billing_floor_and_cascade(self):
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO notice_preferences VALUES('owner','billing',0,0,0)")
        self.db.execute("INSERT INTO notice_preferences VALUES('owner','security',1,1,1)")
        self.db.execute("INSERT INTO notice_preferences VALUES('owner','billing',1,1,0)")
        for number in (1, 2):
            self.db.execute("""
                INSERT INTO account_security_events(account_id,at_ms,kind,object_id)
                VALUES('owner',?,'device_paired','fixture-object-not-for-export')
            """, (1000 + number,))
        for _ in range(2):
            self.db.execute("INSERT OR IGNORE INTO model_quota_notices VALUES('owner','weekly',123,90)")
        self.assertEqual(self.db.execute("""
            SELECT category,count(*) FROM notice_events GROUP BY category ORDER BY category
        """).fetchall(), [('billing', 1), ('security', 2)])
        self.assertEqual(self.db.execute("""
            SELECT category,channel,count(*) FROM notice_delivery GROUP BY category,channel ORDER BY category,channel
        """).fetchall(), [('billing', 'email', 1), ('security', 'email', 1), ('security', 'push', 1)])
        count = self.db.execute("SELECT count(*) FROM notice_events WHERE source_id LIKE '%fixture%'").fetchone()
        self.assertEqual(count, (0,))
        self.db.execute("DELETE FROM accounts WHERE id='owner'")
        for table in ('notice_events', 'notice_delivery', 'notice_preferences'):
            self.assertEqual(self.db.execute(f"SELECT count(*) FROM {table}").fetchone(), (0,))

    def test_email_selection_and_notification_outbox_are_unique(self):
        self.db.execute("INSERT INTO notice_emails(account_id,id,address,created_at,billing) VALUES('owner','one','one@example.invalid',1,1)")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("INSERT INTO notice_emails(account_id,id,address,created_at,billing) VALUES('owner','two','two@example.invalid',2,1)")
        for _ in range(2):
            self.db.execute("""
                INSERT OR IGNORE INTO notice_events(account_id,category,kind,source_id,at_ms,in_inbox)
                VALUES('owner','action','invitation','event_1',1,1)
            """)
        self.assertEqual(self.db.execute("SELECT count(*) FROM notice_events").fetchone(), (1,))
        self.assertEqual(self.db.execute("SELECT count(*) FROM notice_delivery").fetchone(), (0,))


if __name__ == "__main__":
    unittest.main()
