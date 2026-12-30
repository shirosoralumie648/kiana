"""Exercise the production batch SQL with synthetic SQLite accounts."""
import re
import sqlite3
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCE = (ROOT / 'src/service/notices/delivery/unread.rs').read_text()


def sql(prefix):
    matches = [s for s in re.findall(r'"([^"]*)"', SOURCE, re.S) if s.startswith(prefix)]
    if len(matches) != 1:
        raise AssertionError((prefix, len(matches)))
    return matches[0]


class UnreadBatchTest(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.db.execute('PRAGMA foreign_keys=ON')
        for path in sorted((ROOT / 'migrations').glob('*.sql')):
            self.db.executescript(path.read_text())
        for account in ('owner', 'other'):
            self.db.execute('INSERT INTO accounts VALUES(?,?,1)', (account, account))
            self.db.execute("INSERT INTO notice_preferences VALUES(?,'progress',1,1,0)", (account,))
            self.db.execute("INSERT INTO notice_emails(account_id,id,address,created_at,verified_at) VALUES(?,?,?,1,1)", (account, account+'-address', account+'@example.invalid'))
            self.db.execute('INSERT INTO notice_unread_option VALUES(?,1)', (account,))
        self.addCleanup(self.db.close)

    def event(self, account, source, at, inbox=1):
        self.db.execute("INSERT INTO notice_events(account_id,category,kind,source_id,at_ms,in_inbox) VALUES(?,'progress','task_progress',?,?,?)", (account, source, at, inbox))

    def claim(self, at):
        self.db.execute(sql('INSERT OR IGNORE INTO notice_unread_batch'), (at,))
        return self.db.execute(sql('UPDATE notice_unread_batch SET lease_until=?2,generation='), (at, at + 120000)).fetchall()

    def freeze(self, batch, at):
        bid, _, gen = batch[:3]
        self.db.execute(sql('UPDATE notice_unread_batch SET cutoff='), (bid, gen))
        self.db.execute(sql('INSERT OR IGNORE INTO notice_unread_member'), (bid, gen, at))
        self.db.execute(sql('INSERT OR IGNORE INTO notice_unread_event'), (bid, gen))
        self.db.execute(sql('UPDATE notice_unread_late SET batch_id='), (bid, gen, at))

    def eligible(self, batch, now):
        bid, _, gen = batch[:3]
        return self.db.execute(sql('UPDATE notice_unread_batch SET address_id='), (bid, gen, batch[1]+'-address', now, max(0, now - 172800000), 0)).fetchone()

    def test_three_windows_all_and_partial_read_and_account_isolation(self):
        for read_count in (0, 2, 3):
            with self.subTest(read_count=read_count):
                self.db.execute('SAVEPOINT case_')
                for n in range(3):
                    self.event('owner', f'e{n}', 900000 * (n+1) + 1)
                self.event('other', 'other', 900001)
                self.db.execute('UPDATE notice_events SET read_at=1 WHERE account_id=? AND id IN (SELECT id FROM notice_events WHERE account_id=? ORDER BY id LIMIT ?)', ('owner', 'owner', read_count))
                batch = next(row for row in self.claim(5000000) if row[1] == 'owner')
                self.freeze(batch, 5000000)
                self.assertEqual(self.db.execute('SELECT count(*) FROM notice_unread_member WHERE batch_id=?', (batch[0],)).fetchone()[0], 3)
                self.assertEqual(bool(self.eligible(batch, 5000001)), read_count < 3)
                self.db.execute('ROLLBACK TO case_')
                self.db.execute('RELEASE case_')

    def test_retry_rechecks_reads_and_new_window_stays_outside_snapshot(self):
        self.event('owner', 'old', 900001)
        first = self.claim(2000000)[0]
        self.freeze(first, 2000000)
        self.assertIsNotNone(self.eligible(first, 2000001))
        self.db.execute(sql('UPDATE notice_unread_batch SET attempts=attempts+1'), (first[0], first[2], 3000000, 2000001))
        self.event('owner', 'new', 2700001)
        self.db.execute("UPDATE notice_events SET read_at=1 WHERE source_id='old'")
        retry = self.db.execute(sql('UPDATE notice_unread_batch SET lease_until=?2,generation='), (3000000, 3120000)).fetchone()
        self.assertIsNone(self.eligible(retry, 3000001))
        self.assertEqual(self.db.execute('SELECT count(*) FROM notice_unread_member WHERE batch_id=?', (first[0],)).fetchone()[0], 1)
        self.assertIsNone(self.eligible(first, 3000001))

    def test_new_event_in_frozen_window_gets_its_own_later_batch(self):
        self.event('owner', 'old', 900001)
        first = self.claim(2000000)[0]
        self.freeze(first, 2000000)
        self.event('owner', 'late', 900002)
        self.db.execute("UPDATE notice_events SET read_at=1 WHERE source_id='old'")
        self.assertIsNone(self.eligible(first, 2000001))
        self.db.execute(sql('UPDATE notice_delivery SET state='), (first[0], first[2], 'cancelled', None, 2000001, 2000001, 0))
        self.db.execute(sql("UPDATE notice_unread_batch SET state='complete'"), (first[0], first[2], 2000001, 2000001))
        second = self.claim(2000002)[0]
        self.assertNotEqual(first[0], second[0])
        self.freeze(second, 2000002)
        self.assertIsNotNone(self.eligible(second, 2000003))

    def test_late_event_survives_opt_out_after_first_batch_frozen(self):
        self.event('owner', 'old', 900001)
        first = self.claim(2000000)[0]
        self.freeze(first, 2000000)
        self.db.execute("UPDATE notice_unread_option SET progress_email=0 WHERE account_id='owner'")
        self.event('owner', 'late', 900002)
        self.db.execute(sql('UPDATE notice_delivery SET state='), (first[0], first[2], 'sent', 'accepted', 2000001, 2000001, 0))
        self.db.execute(sql("UPDATE notice_unread_batch SET state='complete'"), (first[0], first[2], 2000001, 2000001))
        second = self.claim(2000002)[0]
        self.freeze(second, 2000002)
        self.assertIsNotNone(self.eligible(second, 2000003))

    def test_expired_generation_and_expired_events_do_not_send(self):
        self.event('owner', 'old', 900001)
        first = self.claim(2000000)[0]
        self.freeze(first, 2000000)
        second = self.db.execute(sql('UPDATE notice_unread_batch SET lease_until=?2,generation='), (2120001, 2240001)).fetchone()
        self.assertIsNone(self.eligible(first, 2120002))
        self.assertIsNotNone(self.eligible(second, 2120002))
        third = self.db.execute(sql('UPDATE notice_unread_batch SET lease_until=?2,generation='), (180000000, 180120000)).fetchone()
        self.assertIsNone(self.eligible(third, 180000001))

    def test_racing_workers_keep_one_key_and_recheck_recipient_and_deletion(self):
        self.event('owner', 'one', 900001)
        batch = self.claim(2000000)[0]
        self.assertEqual(self.claim(2000001), [])
        self.freeze(batch, 2000000)
        self.assertIsNotNone(self.eligible(batch, 2000002))
        retry = self.claim(2120001)[0]
        self.assertEqual(batch[0], retry[0])
        self.assertGreater(retry[2], batch[2])
        self.assertIsNone(self.eligible(batch, 2120002))
        self.assertIsNotNone(self.eligible(retry, 2120002))
        self.db.execute("UPDATE notice_emails SET blocked_at=1 WHERE account_id='owner'")
        self.assertIsNone(self.eligible(retry, 2120003))
        self.db.execute("UPDATE notice_emails SET blocked_at=NULL")
        self.db.execute("INSERT INTO account_deletions VALUES('owner',1,2,3)")
        self.assertIsNone(self.eligible(retry, 2120004))
        self.assertEqual(self.claim(2300000), [])

    def test_ordinary_claim_keeps_urgent_push_retry_and_unmapped_windows(self):
        source = (ROOT / 'src/service/notices/delivery.rs').read_text()
        ordinary = next(q for q in re.findall(r'"([^"]*)"', source, re.S)
                        if q.startswith('UPDATE notice_delivery SET lease_until=?2 WHERE id IN'))
        self.db.execute("UPDATE notice_preferences SET push=1 WHERE account_id='owner'")
        self.event('owner', 'normal', 900001)
        for category in ('security', 'action', 'billing'):
            self.db.execute("INSERT INTO notice_delivery(id,account_id,category,channel,closed_at,due_at) VALUES(?,'owner',?,'email',1800000,1800000)", (category, category))
        self.db.execute("INSERT INTO notice_delivery(id,account_id,category,channel,closed_at,due_at) VALUES('legacy','owner','progress','email',900000,900000)")
        self.event('owner', 'retry', 1800001)
        self.db.execute("UPDATE notice_delivery SET attempts=1 WHERE closed_at=2700000")
        self.event('owner', 'in-flight', 2700001)
        self.db.execute("UPDATE notice_delivery SET address_id='owner-address' WHERE closed_at=3600000")
        jobs = self.db.execute(ordinary, (4000000, 4120000)).fetchall()
        self.assertEqual({row[0] for row in jobs if row[6]==1800000 and row[3]=='email'}, {'security','action','billing'})
        self.assertEqual(sum(row[3]=='push' for row in jobs), 3)
        self.assertEqual({row[6] for row in jobs if row[2:4]==('progress','email')}, {900000,2700000,3600000})
        batch = self.claim(4000001)[0]
        self.freeze(batch, 4000001)
        rows = self.db.execute("SELECT category,channel,closed_at FROM notice_delivery JOIN notice_unread_member ON delivery_id=id").fetchall()
        self.assertEqual(rows, [('progress','email',1800000)])

    def test_quiet_does_not_keep_read_or_expired_batches_alive(self):
        for expired in (False, True):
            with self.subTest(expired=expired):
                self.db.execute("SAVEPOINT snapshot")
                self.event('owner', 'one', 900001)
                batch = self.claim(2000000)[0]
                waiting = sql("SELECT 1 AS waiting")
                self.assertIsNotNone(self.db.execute(waiting, ('owner', 0, 2000000)).fetchone())
                self.freeze(batch, 2000000)
                self.db.execute(sql('UPDATE notice_unread_batch SET attempts=attempts+1'),
                                (batch[0], batch[2], 2900000, 2000001))
                if not expired:
                    self.db.execute("UPDATE notice_events SET read_at=2000002")
                at = 174600000 if expired else 2900001
                cutoff = max(0, at - 172800000)
                self.assertIsNone(self.db.execute(waiting, ('owner', cutoff, at)).fetchone())
                retry = self.claim(at)[0]
                self.assertIsNone(self.db.execute(sql('SELECT 1 AS present'), (retry[0],retry[2],cutoff)).fetchone())
                self.db.execute(sql('UPDATE notice_delivery SET state='), (retry[0],retry[2],'cancelled','already_read',at,at,cutoff))
                self.db.execute(sql("UPDATE notice_unread_batch SET state='complete'"), (retry[0],retry[2],at,at))
                notices = (ROOT / 'src/service/notices.rs').read_text()
                history = next(q for q in re.findall(r'"([^"]*)"', notices, re.S) if q.startswith('SELECT category,channel,state,CASE'))
                self.assertEqual(self.db.execute(history, ('owner',)).fetchone()[3], 'expired' if expired else 'already_read')
                self.assertEqual(self.claim(at+1), [])
                self.db.execute("ROLLBACK TO snapshot")
                self.db.execute("RELEASE snapshot")

    def test_retry_backoff_is_not_released_by_quiet_changes(self):
        self.event('owner', 'one', 900001)
        batch = self.claim(2000000)[0]
        self.db.execute(sql('UPDATE notice_unread_batch SET quiet_original_due='), (batch[0],batch[2],2200000,2000001,'owner',0))
        retry = self.claim(2200001)[0]
        self.freeze(retry, 2200001)
        self.assertIsNotNone(self.eligible(retry, 2200002))
        self.db.execute(sql('UPDATE notice_unread_batch SET attempts=attempts+1'), (retry[0], retry[2], 3100002, 2200002))
        self.assertEqual(self.db.execute("SELECT due_at,quiet_original_due FROM notice_unread_batch").fetchone(), (3100002,None))
        self.assertEqual(self.claim(2300000), [])

    def test_indexes_bound_backfill_and_event_lookup(self):
        plan = self.db.execute("EXPLAIN QUERY PLAN SELECT id FROM notice_events WHERE account_id=? AND category=? AND at_ms>=? AND at_ms<?", ('owner', 'progress', 1, 2)).fetchall()
        self.assertIn('notice_events_delivery_window', str(plan))
        plan = self.db.execute('EXPLAIN QUERY PLAN SELECT delivery_id FROM notice_email_event WHERE event_id=?', (1,)).fetchall()
        self.assertIn('notice_email_event_by_event', str(plan))
        for table in ('notice_unread_member', 'notice_unread_late'):
            plan = self.db.execute(f'EXPLAIN QUERY PLAN SELECT event_id FROM {table} WHERE batch_id=?' if table.endswith('late') else f'EXPLAIN QUERY PLAN SELECT delivery_id FROM {table} WHERE batch_id=?', ('batch',)).fetchall()
            self.assertIn(f'{table}_by_batch', str(plan))

    def test_quiet_revision_blocks_stale_deferral_and_save_restores_batch_due(self):
        self.event('owner', 'event', 900001)
        self.db.execute("INSERT INTO notice_quiet(account_id,start_minute,end_minute,offset_minute,timezone,revision) VALUES('owner',1320,480,0,'America/New_York',1)")
        batch = self.claim(2000000)[0]
        self.db.execute("UPDATE notice_quiet SET revision=2 WHERE account_id='owner'")
        stale = self.db.execute(sql('UPDATE notice_unread_batch SET quiet_original_due='), (batch[0],batch[2],9000000,2000001,'owner',1))
        self.assertEqual(stale.rowcount,0)
        self.db.execute(sql('UPDATE notice_unread_batch SET lease_until=0 WHERE'), (batch[0],batch[2],'owner',1))
        batch = self.db.execute(sql('UPDATE notice_unread_batch SET lease_until=?2,generation='), (2000002,2120002)).fetchone()
        self.db.execute(sql('UPDATE notice_unread_batch SET quiet_original_due='), (batch[0],batch[2],9000000,2000003,'owner',2))
        self.assertEqual(self.db.execute('SELECT due_at,quiet_original_due FROM notice_unread_batch WHERE id=?',(batch[0],)).fetchone(),(9000000,1800000))
        notices = (ROOT / 'src/service/notices.rs').read_text()
        restore = next(q for q in re.findall(r'"([^"]*)"',notices,re.S) if q.startswith('UPDATE notice_unread_batch SET due_at=max'))
        self.db.execute("UPDATE notice_quiet SET revision=3 WHERE account_id='owner'")
        self.db.execute(restore,('owner',2000004,1))
        self.assertEqual(self.db.execute('SELECT due_at,quiet_original_due FROM notice_unread_batch WHERE id=?',(batch[0],)).fetchone(),(2000004,None))

    def test_email_without_inbox_is_not_swallowed(self):
        self.event('owner', 'email-only', 900001, inbox=0)
        batch = self.claim(2000000)[0]
        self.freeze(batch, 2000000)
        self.assertIsNotNone(self.eligible(batch, 2000001))


if __name__ == '__main__':
    unittest.main()
