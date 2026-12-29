"""Legacy notification acknowledgements, using SQLite only and no transport."""

import os
import pathlib
import re
import sqlite3
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
MIGRATIONS = pathlib.Path(os.environ.get("KIANA_MIGRATIONS_DIR", ROOT / "migrations"))
NOTICE = (ROOT / "src/service/notices.rs").read_text()
PUSH = (ROOT / "src/service/push.rs").read_text()


def statement(source, prefix):
    return re.search(r'"(' + re.escape(prefix) + r'[\s\S]*?)"', source).group(1)


MARK = statement(NOTICE, "UPDATE notice_push_deferred SET state='acknowledged'")
FINISH = statement(NOTICE, "UPDATE notice_delivery SET state='sent'")
TAKE_NOTICE = statement(NOTICE, "DELETE FROM notice_push_pending WHERE session_digest=?1")
TAKE_QUOTA = statement(PUSH, "UPDATE model_quota_push SET pending=0 WHERE session_digest=?1 AND pending=1")
READY = statement(PUSH, "UPDATE pm_push SET inflight_ready=0,inflight_until=0,inflight_attempts=0")


class LegacyAckTest(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.db.execute("PRAGMA foreign_keys=ON")
        for migration in sorted(MIGRATIONS.glob("*.sql")):
            self.db.executescript(migration.read_text())
        self.db.execute("INSERT INTO accounts(id,github_id,created_at) VALUES('a','gha',1)")
        self.db.executemany(
            "INSERT INTO browser_sessions(digest,account_id,expires_at) VALUES(?,'a',10000)", [("a1",), ("a2",)]
        )
        self.db.executemany(
            "INSERT INTO pm_push(session_digest,desk,endpoint,expires_at,inflight_ready,inflight_until,notice_generation) VALUES(?,'desk',?,10000,1,900,2)",
            [("a1", "mock1"), ("a2", "mock2")],
        )
        self.db.execute(
            "INSERT INTO notice_delivery(account_id,category,channel,closed_at,id,due_at) VALUES('a','action','push',10,'job',10)"
        )
        self.db.executemany(
            "INSERT INTO notice_push_deferred(delivery_id,session_digest,trusted,generation,at_ms) VALUES('job',?,0,?,100)",
            [("a1", 1), ("a2", 2)],
        )
        self.db.execute("INSERT INTO notice_push_pending VALUES('a1',100)")
        self.db.execute("INSERT INTO model_quota_push(session_digest,opted_at,pending) VALUES('a1',1,1)")
        self.db.commit()

    def tearDown(self):
        self.db.close()

    def notice(self, sid="a1", account="a", at=200, cutoff=1):
        args = (sid, account, at, cutoff)
        with self.db:
            self.db.execute(MARK, args)
            self.db.execute(FINISH, args)
            rows = self.db.execute(TAKE_NOTICE, args).fetchall()
            self.db.execute(READY, args)
        return rows

    def quota(self, sid="a1", account="a", at=200, cutoff=1):
        args = (sid, account, at, cutoff)
        with self.db:
            rows = self.db.execute(TAKE_QUOTA, args).fetchall()
            self.db.execute(READY, args)
        return rows

    def test_legacy_notice_marks_only_its_covered_associations(self):
        self.assertEqual(self.notice(), [(100,)])
        self.assertEqual(
            self.db.execute("SELECT session_digest,state FROM notice_push_deferred ORDER BY session_digest").fetchall(),
            [("a1", "acknowledged"), ("a2", "pending")],
        )
        self.assertEqual(self.db.execute("SELECT state FROM notice_delivery WHERE id='job'").fetchone(), ("pending",))
        # Quota still waits, so its scheduled wake must survive.
        self.assertEqual(
            self.db.execute("SELECT inflight_ready FROM pm_push WHERE session_digest='a1'").fetchone(), (1,)
        )
        self.assertEqual(self.quota(), [("a1",)])
        self.assertEqual(
            self.db.execute("SELECT inflight_ready,inflight_until FROM pm_push WHERE session_digest='a1'").fetchone(),
            (0, 0),
        )
        self.assertEqual(self.notice(), [])

    def test_pause_inflight_or_wrong_account_consumes_nothing(self):
        for column, value in [("pause_until", 500), ("inflight_id", "claim")]:
            self.db.execute(f"UPDATE pm_push SET {column}=? WHERE session_digest='a1'", (value,))
            self.assertEqual(self.notice(), [])
            self.assertEqual(self.quota(), [])
            self.assertEqual(
                self.db.execute("SELECT state FROM notice_push_deferred WHERE session_digest='a1'").fetchone(),
                ("pending",),
            )
            self.db.execute(
                f"UPDATE pm_push SET {column}=? WHERE session_digest='a1'", (0 if column == "pause_until" else None,)
            )
        self.assertEqual(self.notice(account="other"), [])
        self.assertEqual(self.quota(account="other"), [])
        self.assertEqual(
            self.db.execute("SELECT inflight_ready FROM pm_push WHERE session_digest='a1'").fetchone(), (1,)
        )

    def test_stale_notice_not_acknowledged_and_new_work_not_cleared(self):
        self.db.execute(
            'UPDATE pm_push SET event=\'review\',items=\'[{"kind":"review","ticketId":"x"}]\' WHERE session_digest=\'a1\''
        )
        self.assertEqual(self.notice(cutoff=101), [(100,)])
        self.assertEqual(
            self.db.execute("SELECT state FROM notice_push_deferred WHERE session_digest='a1'").fetchone(), ("pending",)
        )
        self.assertEqual(self.quota(), [("a1",)])
        self.assertEqual(
            self.db.execute("SELECT inflight_ready FROM pm_push WHERE session_digest='a1'").fetchone(), (1,)
        )
        # A later event survives the prior acknowledgement.
        self.db.execute("INSERT INTO notice_push_pending VALUES('a1',201)")
        self.db.execute("UPDATE pm_push SET notice_generation=notice_generation+1 WHERE session_digest='a1'")
        self.assertEqual(
            self.db.execute("SELECT at_ms FROM notice_push_pending WHERE session_digest='a1'").fetchone(), (201,)
        )

    def test_future_queues_do_not_cause_early_wakes_but_due_queues_are_kept(self):
        digest = pathlib.Path(
            os.environ.get("KIANA_PUSH_DIGEST_SOURCE", ROOT / "src/service/push/digest.rs")
        ).read_text()
        next_sql = re.search(r'"(SELECT min\(due\) AS due FROM \(.*?\))"', digest, re.S).group(1)
        self.db.execute("DELETE FROM notice_push_pending WHERE session_digest='a1'")
        self.db.execute("DELETE FROM model_quota_push WHERE session_digest='a1'")
        cases = [
            ('pending=\'{"h":"task"}\',due_at=?', "due_at"),
            ("deferred='[{}]',deferred_until=?", "deferred_until"),
            ("paused_items='[{}]',pause_retry_at=?", "pause_retry_at"),
            ('paused_pending=\'{"h":"task"}\',pause_retry_at=?', "pause_retry_at"),
            ('pause_due=\'{"h":"task"}\',pause_due_retry_at=?', "pause_due_retry_at"),
            ("pause_legacy_summary=1,pause_due_retry_at=?", "pause_due_retry_at"),
        ]
        for assignment, label in cases:
            for deadline in [300, 200]:
                with self.subTest(queue=label, deadline=deadline):
                    self.db.execute(
                        "UPDATE pm_push SET pending='{}',due_at=NULL,deferred='[]',deferred_until=NULL,paused_items='[]',paused_pending='{}',pause_retry_at=0,pause_due='{}',pause_due_retry_at=0,pause_legacy_summary=0,inflight_ready=1,inflight_until=900 WHERE session_digest='a1'"
                    )
                    self.db.execute(f"UPDATE pm_push SET {assignment} WHERE session_digest='a1'", (deadline,))
                    self.db.execute(READY, ("a1", "a", 200, 1))
                    actual = self.db.execute("SELECT inflight_ready FROM pm_push WHERE session_digest='a1'").fetchone()[
                        0
                    ]
                    self.assertEqual(actual, 0 if deadline > 200 else 1)
                    self.assertEqual(
                        self.db.execute(next_sql, ("desk", 200)).fetchone()[0], 300 if deadline > 200 else 200
                    )
        # A malformed queued row lacking a deadline is retained rather than lost.
        self.db.execute(
            "UPDATE pm_push SET pending='{\"h\":\"task\"}',due_at=NULL,paused_items='[]',paused_pending='{}',pause_due='{}',pause_legacy_summary=0,inflight_ready=1 WHERE session_digest='a1'"
        )
        self.db.execute(READY, ("a1", "a", 200, 1))
        self.assertEqual(
            self.db.execute("SELECT inflight_ready FROM pm_push WHERE session_digest='a1'").fetchone(), (1,)
        )
        self.db.execute(
            "UPDATE pm_push SET pending='{}',paused_notice_at=100,inflight_ready=1 WHERE session_digest='a1'"
        )
        self.db.execute(READY, ("a1", "a", 200, 1))
        self.assertEqual(
            self.db.execute("SELECT inflight_ready FROM pm_push WHERE session_digest='a1'").fetchone(), (1,)
        )

    def test_failure_rolls_back_association_and_notice(self):
        self.db.execute(
            "CREATE TRIGGER fail_take BEFORE DELETE ON notice_push_pending BEGIN SELECT RAISE(ABORT,'forced'); END"
        )
        self.db.commit()
        with self.assertRaises(sqlite3.IntegrityError):
            self.notice()
        self.assertEqual(
            self.db.execute("SELECT state FROM notice_push_deferred WHERE session_digest='a1'").fetchone(), ("pending",)
        )
        self.assertEqual(
            self.db.execute("SELECT at_ms FROM notice_push_pending WHERE session_digest='a1'").fetchone(), (100,)
        )


if __name__ == "__main__":
    unittest.main()
