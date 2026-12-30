"""Offline migration and subscription-isolation checks for #873."""
import sqlite3
import unittest

from push_sqlite_test import MIGRATIONS, add_account, add_device, add_legacy, sql_of, PUSH


class PauseMigrationTest(unittest.TestCase):
    def test_upgrade_preserves_preferences_and_pause_is_per_subscription(self):
        db = sqlite3.connect(':memory:')
        db.row_factory = sqlite3.Row
        db.execute('PRAGMA foreign_keys = ON')
        for path in sorted(MIGRATIONS.glob('*.sql')):
            if path.name < '0029_push_pause.sql':
                db.executescript(path.read_text())
        add_account(db, 'acct-a')
        add_legacy(db, 'browser', 'desk', 'https://example.test/browser', 10000,
                   combine=1, hold_until=8000, pending='{"x":"task"}', due_at=9000)
        add_device(db, 'phone', 'id-phone', 'acct-a', 'desk', 'https://example.test/phone', 10000)
        db.execute('INSERT INTO pm_push_preference(desk,account_id,approval,quiet_start,quiet_end,updated_at) VALUES (?,?,?,?,?,?)',
                   ('desk', 'acct-a', 1, 100, 200, 10))
        db.executescript((MIGRATIONS / '0029_push_pause.sql').read_text())
        row = db.execute('SELECT * FROM pm_push WHERE session_digest=?', ('browser',)).fetchone()
        self.assertEqual((row['pause_until'], row['paused_items'], row['paused_pending'], row['paused_notice_at'], row['paused_quota']),
                         (0, '[]', '{}', None, 0))
        self.assertEqual((row['combine'], row['hold_until'], row['pending'], row['due_at']),
                         (1, 8000, '{"x":"task"}', 9000))
        phone = db.execute('SELECT pause_until,paused_items,paused_pending,paused_notice_at,paused_quota FROM pm_push_device').fetchone()
        self.assertEqual(tuple(phone), (0, '[]', '{}', None, 0))
        db.execute('UPDATE pm_push SET pause_until=? WHERE session_digest=? AND desk=? AND expires_at>?',
                   (5000, 'browser', 'desk', 100))
        self.assertEqual(db.execute('SELECT pause_until FROM pm_push_device').fetchone()[0], 0)
        self.assertEqual(tuple(db.execute('SELECT approval,quiet_start,quiet_end FROM pm_push_preference').fetchone()),
                         (1, 100, 200))
        with self.assertRaises(sqlite3.IntegrityError):
            db.execute('UPDATE pm_push SET pause_until=-1')
        db.execute("INSERT INTO notice_delivery(account_id,category,channel,closed_at,id,due_at) VALUES (?,?,?,?,?,?)",
                   ('acct-a', 'security', 'push', 10, 'job', 10))
        db.execute("INSERT INTO notice_push_deferred(delivery_id,session_digest,trusted,generation,at_ms) VALUES (?,?,?,?,?)", ('job', 'browser', 0, 1, 10))
        self.assertEqual(db.execute("SELECT state FROM notice_delivery WHERE id='job'").fetchone()[0], 'pending')
        db.execute("DELETE FROM notice_delivery WHERE id='job'")
        self.assertEqual(db.execute('SELECT count(*) FROM notice_push_deferred').fetchone()[0], 0)
        db.close()

    def test_other_device_count_uses_only_live_unpaused_subscriptions(self):
        db = sqlite3.connect(':memory:')
        db.row_factory = sqlite3.Row
        db.execute('PRAGMA foreign_keys = ON')
        for path in sorted(MIGRATIONS.glob('*.sql')):
            db.executescript(path.read_text())
        add_account(db, 'acct-a')
        add_legacy(db, 'current', 'desk', 'https://example.test/current', 10000)
        add_legacy(db, 'other', 'desk', 'https://example.test/other', 10000)
        add_device(db, 'phone', 'id-phone', 'acct-a', 'desk', 'https://example.test/phone', 10000,
                   pause_until=500)
        sql = sql_of(PUSH / 'route.rs', 'SELECT count(*) AS n FROM (')
        self.assertEqual(db.execute(sql, ('desk', 100, 'current')).fetchone()['n'], 1)
        self.assertEqual(db.execute(sql, ('desk', 501, 'current')).fetchone()['n'], 2)
        db.close()


if __name__ == '__main__':
    unittest.main()
