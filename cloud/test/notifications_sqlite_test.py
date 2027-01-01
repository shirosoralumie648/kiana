"""Exercise the real notification migration with synthetic accounts only."""
import sqlite3
import unittest
from pathlib import Path

MIGRATIONS = Path(__file__).resolve().parents[1] / "migrations"


def statement(path, prefix):
    source = (MIGRATIONS.parent / "src/service" / path).read_text()
    return prefix + source.split('"' + prefix, 1)[1].split('"', 1)[0]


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

    def test_old_delays_recover_grouping_or_retry_deadline(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        for migration in sorted(MIGRATIONS.glob("*.sql")):
            if migration.name >= "0035_notice_timezone.sql":
                break
            db.executescript(migration.read_text())
        db.execute("INSERT INTO accounts VALUES ('old','123',1)")
        db.execute("INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at) VALUES('old','action','email',1000,9000000)")
        db.execute("INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at,attempts,last_result,updated_at) VALUES('old','billing','email',1000,9000000,2,'temporary',2000)")
        db.execute("INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at,attempts,last_result,updated_at) VALUES('old','security','email',1000,1802000,2,'temporary',2000)")
        # Only pushes not already handed to the pause/ACK queue can be rescheduled.
        db.execute("INSERT INTO notice_delivery(id,account_id,category,channel,closed_at,due_at) VALUES('paused','old','product','push',1000,9000000)")
        db.execute("INSERT INTO notice_push_deferred(delivery_id,session_digest,trusted,generation,at_ms) VALUES('paused','device',1,1,2000)")
        db.execute("INSERT INTO notice_quiet VALUES('old',1320,480,-240)")
        db.execute("INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at) VALUES('old','progress','push',1000,9000000)")
        db.executescript((MIGRATIONS / "0035_notice_timezone.sql").read_text())
        self.assertEqual(db.execute("SELECT category,quiet_original_due FROM notice_delivery ORDER BY category").fetchall(),
                         [('action', 1000), ('billing', 1802000), ('product', None), ('progress', 1000), ('security', None)])
        self.assertEqual(db.execute("SELECT * FROM notice_quiet").fetchone(),
                         ('old', 1320, 480, -240, None, 0))

    def test_quiet_reschedule_preserves_backoff_and_rejects_stale_lease(self):
        db = self.db
        db.execute("INSERT INTO notice_quiet(account_id,start_minute,end_minute,offset_minute,timezone,revision) VALUES('owner',1320,480,-240,'America/New_York',1)")
        db.execute("INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at,lease_until,quiet_original_due) VALUES('owner','action','email',1000,9000,5000,2000)")
        db.execute("INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at) VALUES('owner','billing','email',1000,8000)")
        db.execute("INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at,state,quiet_original_due) VALUES('owner','security','email',1000,9000,'cancelled',2000)")
        db.execute("INSERT INTO accounts VALUES ('other','456',1)")
        db.execute("INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at,quiet_original_due) VALUES('other','action','push',1000,9000,2000)")
        save = statement("notices.rs", "INSERT INTO notice_quiet(")
        restore = statement("notices.rs", "UPDATE notice_delivery SET due_at=max(quiet_original_due")
        self.assertIsNone(db.execute(save, ("owner", None, None, 0, None, 0)).fetchone())
        self.assertEqual(db.execute(restore, ("owner", 3000, 0, 0)).rowcount, 0)
        self.assertEqual(db.execute(save, ("owner", None, None, 0, None, 1)).fetchone(), (2,))
        self.assertEqual(db.execute(restore, ("owner", 3000, 0, 1)).rowcount, 1)
        self.assertEqual(db.execute("SELECT due_at FROM notice_delivery WHERE account_id='other'").fetchone(), (9000,))
        job = db.execute("SELECT id FROM notice_delivery WHERE account_id='owner' AND category='action'").fetchone()[0]
        defer = statement("notices/delivery.rs", "UPDATE notice_delivery SET due_at=?3,quiet_original_due=coalesce")
        self.assertEqual(db.execute(defer, (job, 5000, 10000, 9000, "owner", 1)).rowcount, 0)
        release = statement("notices/delivery.rs", "UPDATE notice_delivery SET lease_until=0 WHERE id=?1 AND lease_until=?2")
        db.execute(release, (job, 5000, "owner", 1))
        self.assertEqual(db.execute("SELECT due_at,lease_until FROM notice_delivery WHERE id=?", (job,)).fetchone(), (3000, 0))
        self.assertEqual(db.execute("SELECT due_at FROM notice_delivery WHERE category='billing'").fetchone(), (8000,))
        self.assertEqual(db.execute("SELECT state,due_at FROM notice_delivery WHERE category='security'").fetchone(), ('cancelled', 9000))

    def test_send_guard_rejects_changed_settings_and_lost_lease(self):
        db = self.db
        db.execute("INSERT INTO notice_quiet(account_id,start_minute,end_minute,offset_minute,revision) VALUES('owner',100,200,0,1)")
        db.execute("INSERT INTO notice_delivery(account_id,category,channel,closed_at,due_at,lease_until) VALUES('owner','action','email',1000,1000,5000)")
        job = db.execute("SELECT id FROM notice_delivery").fetchone()[0]
        guard = statement("notices/delivery.rs", "UPDATE notice_delivery SET lease_until=lease_until")
        self.assertIsNotNone(db.execute(guard, (job, 5000, "owner", 1, 3000, 0)).fetchone())
        db.execute("UPDATE notice_quiet SET revision=2 WHERE account_id='owner'")
        self.assertIsNone(db.execute(guard, (job, 5000, "owner", 1, 3000, 0)).fetchone())
        self.assertIsNone(db.execute(guard, (job, 5000, "owner", 2, 5000, 0)).fetchone())
        self.assertIsNone(db.execute(guard, (job, 5000, "other", 0, 3000, 0)).fetchone())
        db.execute("INSERT INTO account_deletions VALUES('owner',1000,2000,NULL)")
        self.assertIsNotNone(db.execute(guard, (job, 5000, "owner", 2, 3000, 0)).fetchone())
        # A delivery can expire between claim and the last check before send.
        self.assertIsNotNone(db.execute(guard, (job, 5000, "owner", 2, 3000, 999)).fetchone())
        self.assertIsNone(db.execute(guard, (job, 5000, "owner", 2, 3001, 1000)).fetchone())
        db.execute("UPDATE account_deletions SET started_at=2500 WHERE account_id='owner'")
        self.assertIsNone(db.execute(guard, (job, 5000, "owner", 2, 3000, 0)).fetchone())


if __name__ == "__main__":
    unittest.main()
