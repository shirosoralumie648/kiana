"""SQLite-only checks for paused notice and quota recording; no network."""

import json
import os
import pathlib
import re
import sqlite3
import unittest

if __package__:
    from .push_sqlite_test import ack_items
else:
    from push_sqlite_test import ack_items

SOURCE = pathlib.Path(
    os.environ.get("KIANA_PUSH_SOURCE", pathlib.Path(__file__).parents[1] / "src/service/push.rs")
).read_text()
DEVICE_PATH = pathlib.Path(
    os.environ.get("KIANA_PUSH_DEVICE_SOURCE", pathlib.Path(__file__).parents[1] / "src/service/push/device.rs")
)
DEVICE = DEVICE_PATH.read_text()
RETRY_MIGRATION = pathlib.Path(__file__).parents[1] / "migrations/0032_push_retry.sql"


def sql(prefix):
    return re.search(r'"(' + re.escape(prefix) + r'[\s\S]*?)"', SOURCE).group(1)


class PauseAlerts(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.db.executescript("""
        CREATE TABLE browser_sessions(digest TEXT,account_id TEXT,expires_at INTEGER);
        CREATE TABLE model_quota_push(session_digest TEXT,opted_at INTEGER,pending INTEGER);
        CREATE TABLE pm_push(session_digest TEXT,desk TEXT,expires_at INTEGER,pause_until INTEGER,paused_quota INTEGER,paused_notice_at INTEGER,endpoint TEXT);
        CREATE TABLE pm_push_device(session_digest TEXT,desk TEXT,account_id TEXT,expires_at INTEGER,pause_until INTEGER,paused_quota INTEGER,paused_notice_at INTEGER,quota_opted_at INTEGER,notice_at INTEGER,quota_pending INTEGER DEFAULT 0,endpoint TEXT);
        INSERT INTO browser_sessions VALUES('a','user',9999),('b','user',9999);
        INSERT INTO model_quota_push VALUES('a',1,0),('b',1,0);
        INSERT INTO pm_push VALUES('a','desk',9999,500,0,NULL,'mock-a'),('b','desk',9999,0,0,NULL,'mock-b');
        INSERT INTO pm_push_device(session_digest,desk,account_id,expires_at,pause_until,paused_quota,paused_notice_at,quota_opted_at,endpoint) VALUES('c','desk','user',9999,500,0,NULL,1,'mock-c'),('d','desk','user',9999,0,0,NULL,1,'mock-d');
        ALTER TABLE pm_push ADD COLUMN notice_generation INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE pm_push ADD COLUMN quota_generation INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE pm_push_device ADD COLUMN notice_generation INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE pm_push_device ADD COLUMN quota_generation INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE pm_push_device ADD COLUMN inflight_id TEXT;
        ALTER TABLE pm_push_device ADD COLUMN inflight_body TEXT;
        ALTER TABLE pm_push_device ADD COLUMN inflight_version TEXT;
        ALTER TABLE pm_push_device ADD COLUMN inflight_until INTEGER DEFAULT 0;
        ALTER TABLE pm_push_device ADD COLUMN inflight_ready INTEGER DEFAULT 0;
        ALTER TABLE pm_push_device ADD COLUMN paused_items TEXT DEFAULT '[]';
        ALTER TABLE pm_push_device ADD COLUMN paused_pending TEXT DEFAULT '{}';
        ALTER TABLE pm_push_device ADD COLUMN pause_retry_at INTEGER DEFAULT 0;
        ALTER TABLE pm_push_device ADD COLUMN pause_due_retry_at INTEGER DEFAULT 0;
        ALTER TABLE pm_push_device ADD COLUMN pause_legacy_summary INTEGER DEFAULT 0;
        ALTER TABLE pm_push_device ADD COLUMN pause_summary TEXT DEFAULT '{}';
        ALTER TABLE pm_push_device ADD COLUMN items TEXT DEFAULT '[]';
        ALTER TABLE pm_push_device ADD COLUMN event TEXT;
        ALTER TABLE pm_push_device ADD COLUMN test_pending INTEGER DEFAULT 0;
        ALTER TABLE pm_push ADD COLUMN inflight_id TEXT;
        ALTER TABLE pm_push ADD COLUMN inflight_body TEXT;
        ALTER TABLE pm_push ADD COLUMN inflight_version TEXT;
        ALTER TABLE pm_push ADD COLUMN inflight_until INTEGER DEFAULT 0;
        ALTER TABLE pm_push ADD COLUMN inflight_ready INTEGER DEFAULT 0;
        ALTER TABLE pm_push ADD COLUMN paused_items TEXT DEFAULT '[]';
        ALTER TABLE pm_push ADD COLUMN paused_pending TEXT DEFAULT '{}';
        ALTER TABLE pm_push ADD COLUMN pause_retry_at INTEGER DEFAULT 0;
        ALTER TABLE pm_push ADD COLUMN pause_due_retry_at INTEGER DEFAULT 0;
        ALTER TABLE pm_push ADD COLUMN pause_legacy_summary INTEGER DEFAULT 0;
        ALTER TABLE pm_push ADD COLUMN pause_summary TEXT DEFAULT '{}';
        ALTER TABLE pm_push ADD COLUMN items TEXT DEFAULT '[]';
        ALTER TABLE pm_push ADD COLUMN event TEXT;
        ALTER TABLE pm_push ADD COLUMN test_pending INTEGER DEFAULT 0;
        ALTER TABLE pm_push ADD COLUMN pause_due TEXT DEFAULT '{}';
        ALTER TABLE pm_push ADD COLUMN alarm_retry_at INTEGER DEFAULT 0;
        ALTER TABLE pm_push_device ADD COLUMN pause_due TEXT DEFAULT '{}';
        ALTER TABLE pm_push_device ADD COLUMN alarm_retry_at INTEGER DEFAULT 0;
        ALTER TABLE pm_push ADD COLUMN inflight_attempts INTEGER DEFAULT 0;
        ALTER TABLE pm_push_device ADD COLUMN inflight_attempts INTEGER DEFAULT 0;
        CREATE TABLE pm_push_digest_transport(trusted INTEGER,session_digest TEXT,endpoint TEXT,state TEXT);
        CREATE TABLE notice_push_pending(session_digest TEXT PRIMARY KEY,at_ms INTEGER);
        CREATE TABLE notice_delivery(id TEXT PRIMARY KEY,state TEXT,last_result TEXT,updated_at INTEGER,lease_until INTEGER);
        CREATE TABLE notice_push_deferred(delivery_id TEXT,session_digest TEXT,trusted INTEGER,generation INTEGER,at_ms INTEGER,state TEXT DEFAULT 'pending',PRIMARY KEY(delivery_id,session_digest,trusted));
        """)
        self.db.executescript(RETRY_MIGRATION.read_text())

    def test_only_paused_subscriptions_record_alerts(self):
        self.db.execute(sql("UPDATE pm_push SET paused_quota=1"), ("desk", 100, "user", 100))
        self.db.execute(sql("UPDATE pm_push_device SET paused_quota=1"), ("desk", "user", 100, 100))
        self.db.execute(
            sql("UPDATE pm_push SET paused_notice_at=max"),
            (
                100,
                100,
                "user",
                json.dumps(
                    [{"sid": "a", "endpoint": "mock-a", "trusted": 0}, {"sid": "c", "endpoint": "mock-c", "trusted": 1}]
                ),
            ),
        )
        self.db.execute(
            sql("UPDATE pm_push_device SET paused_notice_at=max"),
            (
                100,
                100,
                "user",
                json.dumps(
                    [{"sid": "a", "endpoint": "mock-a", "trusted": 0}, {"sid": "c", "endpoint": "mock-c", "trusted": 1}]
                ),
            ),
        )
        self.assertEqual(
            self.db.execute(
                "SELECT session_digest,paused_quota,paused_notice_at FROM pm_push ORDER BY session_digest"
            ).fetchall(),
            [("a", 1, 100), ("b", 0, None)],
        )
        self.assertEqual(
            self.db.execute(
                "SELECT session_digest,paused_quota,paused_notice_at FROM pm_push_device ORDER BY session_digest"
            ).fetchall(),
            [("c", 1, 100), ("d", 0, None)],
        )

    def test_only_paused_devices_are_deferred_not_cancelled(self):
        self.db.execute("UPDATE pm_push SET expires_at=0 WHERE session_digest='b'")
        self.db.execute("UPDATE pm_push_device SET expires_at=0 WHERE session_digest='d'")
        a = self.db.execute(
            sql("UPDATE pm_push SET paused_notice_at=max"),
            (
                100,
                100,
                "user",
                json.dumps(
                    [{"sid": "a", "endpoint": "mock-a", "trusted": 0}, {"sid": "c", "endpoint": "mock-c", "trusted": 1}]
                ),
            ),
        ).fetchall()
        b = self.db.execute(
            sql("UPDATE pm_push_device SET paused_notice_at=max"),
            (
                100,
                100,
                "user",
                json.dumps(
                    [{"sid": "a", "endpoint": "mock-a", "trusted": 0}, {"sid": "c", "endpoint": "mock-c", "trusted": 1}]
                ),
            ),
        ).fetchall()
        self.assertEqual(sorted(a + b), [("mock-a", 500), ("mock-c", 500)])
        self.assertIn("deferred.map_or(NoticeWake::Temporary, NoticeWake::Deferred)", SOURCE)
        delivery = pathlib.Path(
            os.environ.get(
                "KIANA_NOTICE_DELIVERY_SOURCE", pathlib.Path(__file__).parents[1] / "src/service/notices/delivery.rs"
            )
        ).read_text()
        self.assertRegex(delivery, r"NoticeWake::Deferred\(until\)\s*=>\s*\{?\s*return\s+postpone")

    def test_ack_is_atomic_pause_safe_and_preserves_new_generations(self):
        alert = re.search(r'"(UPDATE pm_push_device SET\s+notice_at=CASE WHEN.*?AND \?6>=0)"', DEVICE, re.S).group(1)
        finish = ack_items("pm_push_device", DEVICE_PATH)
        body = json.dumps(
            {
                "notice": True,
                "quota": True,
                "noticeGeneration": 1,
                "quotaGeneration": 1,
                "heldItems": [{"kind": "review", "ticketId": "x"}],
                "heldSummary": {"h": "x"},
                "heldUntil": 600,
                "heldLegacy": True,
            }
        )
        self.db.execute(
            "UPDATE pm_push_device SET pause_until=300,inflight_id='one',inflight_body=?,inflight_version='v',notice_at=100,quota_pending=1,notice_generation=2,quota_generation=2,inflight_attempts=4 WHERE session_digest='c'",
            (body,),
        )
        args = ("c", "desk", "one", 200, "v", 1)
        self.db.execute(alert, args)
        self.db.execute(finish, (*args, "[]", 0, 1))
        self.assertEqual(
            self.db.execute(
                "SELECT inflight_id,notice_at,quota_pending FROM pm_push_device WHERE session_digest='c'"
            ).fetchone(),
            ("one", 100, 1),
        )
        self.db.execute("UPDATE pm_push_device SET pause_until=0 WHERE session_digest='c'")
        self.db.execute(alert, args)
        self.db.execute(finish, (*args, "[]", 0, 1))
        row = self.db.execute(
            "SELECT inflight_id,notice_at,quota_pending,paused_items,paused_pending,pause_retry_at,pause_legacy_summary,pause_due_retry_at,inflight_ready FROM pm_push_device WHERE session_digest='c'"
        ).fetchone()
        self.assertEqual(row[:3], (None, 100, 1))
        self.assertEqual(json.loads(row[3]), [{"kind": "review", "ticketId": "x"}])
        self.assertEqual(json.loads(row[4]), {"h": "x"})
        self.assertEqual(row[5:], (600, 1, 600, 1))
        self.assertEqual(
            self.db.execute("SELECT inflight_attempts FROM pm_push_device WHERE session_digest='c'").fetchone(), (0,)
        )
        self.db.execute(alert, args)
        self.db.execute(finish, (*args, "[]", 0, 1))
        self.assertEqual(
            self.db.execute(
                "SELECT count(*) FROM json_each((SELECT paused_items FROM pm_push_device WHERE session_digest='c'))"
            ).fetchone()[0],
            1,
        )

    def test_legacy_ack_preserves_new_versions_and_moves_held(self):
        delete = re.search(
            r'"(DELETE FROM notice_push_pending WHERE session_digest=\?1 AND EXISTS.*?\?6>=0\))"', DEVICE, re.S
        ).group(1)
        quota = re.search(
            r'"(UPDATE model_quota_push SET pending=0 WHERE session_digest=\?1 AND EXISTS.*?\?6>=0\))"', DEVICE, re.S
        ).group(1)
        finish = ack_items("pm_push", DEVICE_PATH)
        body = json.dumps(
            {
                "notice": True,
                "quota": True,
                "noticeGeneration": 1,
                "quotaGeneration": 1,
                "heldItems": [{"kind": "review", "ticketId": "one"}],
                "heldSummary": {"x": "one"},
                "heldUntil": 400,
                "heldLegacy": True,
            }
        )
        self.db.execute("INSERT INTO notice_push_pending VALUES('a',100)")
        self.db.execute("UPDATE model_quota_push SET pending=1 WHERE session_digest='a'")
        self.db.execute(
            "UPDATE pm_push SET pause_until=0,inflight_id='lease',inflight_body=?,inflight_version='v',notice_generation=2,quota_generation=2 WHERE session_digest='a'",
            (body,),
        )
        args = ("a", "desk", "lease", 200, "v", 1)
        self.db.execute(delete, args)
        self.db.execute(quota, args)
        self.db.execute(finish, (*args, "[]", 0, 1))
        self.assertEqual(
            self.db.execute("SELECT at_ms FROM notice_push_pending WHERE session_digest='a'").fetchone(), (100,)
        )
        self.assertEqual(
            self.db.execute("SELECT pending FROM model_quota_push WHERE session_digest='a'").fetchone(), (1,)
        )
        row = self.db.execute(
            "SELECT inflight_id,paused_items,paused_pending,pause_retry_at,pause_legacy_summary,pause_due_retry_at,inflight_ready FROM pm_push WHERE session_digest='a'"
        ).fetchone()
        self.assertIsNone(row[0])
        self.assertEqual(json.loads(row[1]), [{"kind": "review", "ticketId": "one"}])
        self.assertEqual(json.loads(row[2]), {"x": "one"})
        self.assertEqual(row[3:], (400, 1, 400, 1))
        self.db.execute(
            "UPDATE pm_push SET inflight_id='new',inflight_body=?,inflight_version='v',notice_generation=1,quota_generation=1 WHERE session_digest='a'",
            (body,),
        )
        new_args = ("a", "desk", "new", 200, "v", 1)
        self.db.execute(delete, new_args)
        self.db.execute(quota, new_args)
        self.db.execute(finish, (*new_args, "[]", 0, 1))
        self.assertIsNone(self.db.execute("SELECT at_ms FROM notice_push_pending WHERE session_digest='a'").fetchone())
        self.assertEqual(
            self.db.execute("SELECT pending FROM model_quota_push WHERE session_digest='a'").fetchone(), (0,)
        )

    def test_associated_job_waits_for_all_and_ack_includes_older_generations(self):
        associate = (
            re.search(
                r'let\s+assoc_sql\s*=\s*format!\(\s*"(UPDATE notice_push_deferred SET state=.*?)"\s*,\s*selection.table.name\(\)\s*\)',
                DEVICE,
                re.S,
            )
            .group(1)
            .replace("{}", "pm_push_device")
        )
        finish = re.search(
            r'"(UPDATE notice_delivery SET state=\'sent\'.*?AND p.inflight_version=\?5\))"', DEVICE, re.S
        ).group(1)
        self.db.execute("INSERT INTO notice_delivery VALUES('job','pending',NULL,0,0)")
        self.db.executemany(
            "INSERT INTO notice_push_deferred VALUES(?,?,?,?,?,?)",
            [("job", "c", 1, 1, 100, "pending"), ("job", "d", 1, 1, 100, "pending")],
        )
        body = json.dumps({"notice": True, "noticeGeneration": 2})
        self.db.execute(
            "UPDATE pm_push_device SET pause_until=0,inflight_id='claim',inflight_body=?,inflight_version='v' WHERE session_digest='c'",
            (body,),
        )
        args = ("c", "desk", "claim", 200, "v", 1)
        self.db.execute(associate, args)
        self.db.execute(finish.replace("TABLE_FINISH", "pm_push_device"), args)
        self.assertEqual(self.db.execute("SELECT state FROM notice_delivery WHERE id='job'").fetchone(), ("pending",))
        self.assertEqual(
            self.db.execute("SELECT state FROM notice_push_deferred WHERE session_digest='c'").fetchone(),
            ("acknowledged",),
        )
        self.db.execute("UPDATE notice_push_deferred SET state='invalid' WHERE session_digest='d'")
        self.db.execute(finish.replace("TABLE_FINISH", "pm_push_device"), args)
        self.assertEqual(self.db.execute("SELECT state FROM notice_delivery WHERE id='job'").fetchone(), ("sent",))

    def test_association_cleanup_recovers_revocation_and_preserves_partial_ack(self):
        delivery = pathlib.Path(
            os.environ.get(
                "KIANA_NOTICE_DELIVERY_SOURCE", pathlib.Path(__file__).parents[1] / "src/service/notices/delivery.rs"
            )
        ).read_text()
        section = delivery[
            delivery.index("Recover associations") : delivery.index(
                "]).await?;", delivery.index("Recover associations")
            )
        ]
        statements = re.findall(r'stmt\(&db,"(.*?)",\s*&\[.*?\]\)\?', section, re.S)
        self.assertEqual(len(statements), 4)
        self.db.executemany(
            "INSERT INTO notice_delivery VALUES(?,?,?,?,?)",
            [("one", "pending", None, 0, 0), ("two", "pending", None, 0, 0)],
        )
        self.db.executemany(
            "INSERT INTO notice_push_deferred VALUES(?,?,?,?,?,?)",
            [
                ("one", "missing", 1, 1, 150, "pending"),
                ("one", "c", 1, 1, 150, "acknowledged"),
                ("two", "missing", 1, 1, 150, "pending"),
            ],
        )
        for statement, args in zip(statements, [(200, 1), (200,), (200, 1), ()]):
            self.db.execute(statement, args)
        self.assertEqual(self.db.execute("SELECT state FROM notice_delivery WHERE id='one'").fetchone(), ("sent",))
        self.assertEqual(self.db.execute("SELECT state FROM notice_delivery WHERE id='two'").fetchone(), ("pending",))
        self.assertEqual(
            self.db.execute("SELECT count(*) FROM notice_push_deferred WHERE delivery_id='two'").fetchone(), (0,)
        )

    def test_association_only_validated_selected_endpoints(self):
        self.assertIn("endpoint(&target.endpoint,env).is_ok()).take(20)", SOURCE)
        insert = sql(
            "INSERT OR IGNORE INTO notice_push_deferred(delivery_id,session_digest,trusted,generation,at_ms)\n          SELECT ?1,session_digest,1"
        )
        allowed = json.dumps(
            [{"sid": "c", "endpoint": "mock-c", "trusted": 1}, {"sid": "d", "endpoint": "old-endpoint", "trusted": 1}]
        )
        self.db.execute(insert, ("job", 200, "user", allowed))
        self.assertEqual(self.db.execute("SELECT session_digest FROM notice_push_deferred").fetchall(), [("c",)])
        # The endpoint can change after validation: the transaction then omits it.
        self.db.execute("DELETE FROM notice_push_deferred")
        self.db.execute("UPDATE pm_push_device SET endpoint='new-endpoint' WHERE session_digest='c'")
        self.db.execute(insert, ("job", 200, "user", allowed))
        self.assertEqual(self.db.execute("SELECT session_digest FROM notice_push_deferred").fetchall(), [])

    def test_active_failure_and_paused_device_keep_independent_durable_work(self):
        allowed = json.dumps(
            [{"sid": "c", "endpoint": "mock-c", "trusted": 1}, {"sid": "d", "endpoint": "mock-d", "trusted": 1}]
        )
        self.db.execute("INSERT INTO notice_delivery VALUES('job','pending',NULL,0,0)")
        paused = sql("UPDATE pm_push_device SET paused_notice_at=max")
        active = sql("UPDATE pm_push_device SET notice_at=max")
        link = sql(
            "INSERT OR IGNORE INTO notice_push_deferred(delivery_id,session_digest,trusted,generation,at_ms)\n          SELECT ?1,session_digest,1"
        )
        self.db.execute(paused, (100, 100, "user", allowed)).fetchall()
        self.db.execute(active, (100, 100, "user", allowed))
        self.db.execute(link, ("job", 100, "user", allowed))
        # No ACK after an active endpoint failure: active has retry due, paused is retained.
        self.assertEqual(
            self.db.execute(
                "SELECT inflight_ready,inflight_until,notice_at FROM pm_push_device WHERE session_digest='d'"
            ).fetchone(),
            (1, 30100, 100),
        )
        self.assertEqual(
            self.db.execute("SELECT paused_notice_at FROM pm_push_device WHERE session_digest='c'").fetchone(), (100,)
        )
        self.assertEqual(
            self.db.execute(
                "SELECT count(*) FROM notice_push_deferred WHERE delivery_id='job' AND state='pending'"
            ).fetchone(),
            (2,),
        )
        self.assertEqual(self.db.execute("SELECT state FROM notice_delivery WHERE id='job'").fetchone(), ("pending",))

    def test_schedule_failure_releases_job_and_retains_durable_alert(self):
        allowed = json.dumps([{"sid": "d", "endpoint": "mock-d", "trusted": 1}])
        self.db.execute("INSERT INTO notice_delivery VALUES('job','pending',NULL,0,0)")
        self.db.execute(sql("UPDATE pm_push_device SET notice_at=max"), (100, 100, "user", allowed))
        self.db.execute(
            sql(
                "INSERT OR IGNORE INTO notice_push_deferred(delivery_id,session_digest,trusted,generation,at_ms)\n          SELECT ?1,session_digest,1"
            ),
            ("job", 100, "user", allowed),
        )
        self.db.execute(sql("DELETE FROM notice_push_deferred WHERE delivery_id=? AND state='pending'"), ("job",))
        self.assertEqual(
            self.db.execute("SELECT count(*) FROM notice_push_deferred WHERE delivery_id='job'").fetchone(), (0,)
        )
        self.assertEqual(
            self.db.execute("SELECT inflight_ready,notice_at FROM pm_push_device WHERE session_digest='d'").fetchone(),
            (1, 100),
        )
        self.assertEqual(self.db.execute("SELECT state FROM notice_delivery WHERE id='job'").fetchone(), ("pending",))

    def test_alarm_recovery_includes_paused_and_batches_fairly(self):
        delivery = pathlib.Path(
            os.environ.get(
                "KIANA_NOTICE_DELIVERY_SOURCE", pathlib.Path(__file__).parents[1] / "src/service/notices/delivery.rs"
            )
        ).read_text()
        scan = re.search(r'"(SELECT account_id FROM \(.*?LIMIT 100)"', delivery, re.S).group(1)
        self.db.execute("UPDATE pm_push_device SET paused_notice_at=100 WHERE session_digest='c'")
        for n in range(101):
            self.db.execute(
                "INSERT INTO pm_push_device(session_digest,desk,account_id,expires_at,pause_until,paused_quota,paused_notice_at,quota_opted_at,endpoint) VALUES(?,?,?,?,?,?,?,?,?)",
                (f"s{n}", "desk", f"u{n:03}", 9999, 500, 1, None, 1, "mock"),
            )
        first = self.db.execute(scan, (200,)).fetchall()
        self.assertEqual(len(first), 100)
        for (account,) in first:
            self.db.execute("UPDATE pm_push_device SET alarm_retry_at=900200 WHERE account_id=?", (account,))
        second = self.db.execute(scan, (200,)).fetchall()
        self.assertGreater(len(second), 0)
        self.assertIn(("user",), second)
        self.assertFalse(set(first) & set(second))
        self.assertEqual(
            self.db.execute("SELECT inflight_until FROM pm_push_device WHERE session_digest='c'").fetchone(), (0,)
        )

    def test_alarm_recovery_finds_only_live_queued_digest_subscriptions(self):
        delivery = pathlib.Path(
            os.environ.get(
                "KIANA_NOTICE_DELIVERY_SOURCE", pathlib.Path(__file__).parents[1] / "src/service/notices/delivery.rs"
            )
        ).read_text()
        scan = re.search(r'"(SELECT account_id FROM \(.*?LIMIT 100)"', delivery, re.S).group(1)
        self.db.execute("INSERT INTO pm_push_digest_transport VALUES(1,'d','mock-d','queued')")
        self.assertEqual(self.db.execute(scan, (200,)).fetchall(), [("user",)])
        self.db.execute("UPDATE pm_push_digest_transport SET state='unknown'")
        self.assertEqual(self.db.execute(scan, (200,)).fetchall(), [])
        self.db.execute("UPDATE pm_push_digest_transport SET state='queued',endpoint='wrong'")
        self.assertEqual(self.db.execute(scan, (200,)).fetchall(), [])

    def test_expired_quota_claim_clears_only_matching_snapshot_and_new_event_wakes(self):
        digest = pathlib.Path(
            os.environ.get("KIANA_PUSH_DIGEST_SOURCE", pathlib.Path(__file__).parents[1] / "src/service/push/digest.rs")
        ).read_text()
        clear = re.search(
            r'"(UPDATE pm_push_device SET quota_pending=0 WHERE session_digest=\?1 AND desk=\?2 AND inflight_id=\?3 AND inflight_body=\?4 AND notice_generation=\?5 AND quota_generation=\?6 AND pause_until<=\?7 AND expires_at>\?7 AND inflight_version IS \?8)"',
            digest,
        ).group(1)
        self.db.execute(
            "UPDATE pm_push_device SET pause_until=0,inflight_id='claim',inflight_body='old',inflight_version='v1',notice_generation=2,quota_generation=3,quota_pending=1 WHERE session_digest='c'"
        )
        self.assertEqual(self.db.execute(clear, ("c", "desk", "claim", "old", 2, 2, 200, "v1")).rowcount, 0)
        self.assertEqual(self.db.execute(clear, ("c", "desk", "claim", "changed", 2, 3, 200, "v1")).rowcount, 0)
        self.assertEqual(self.db.execute(clear, ("c", "desk", "claim", "old", 2, 3, 200, "stale")).rowcount, 0)
        self.assertEqual(self.db.execute(clear, ("c", "desk", "claim", "old", 2, 3, 200, "v1")).rowcount, 1)
        wake = sql("UPDATE pm_push_device SET quota_pending=1\n")
        self.assertIn("c", [row[0] for row in self.db.execute(wake, (200, "desk", "user", 200)).fetchall()])

    def test_no_ack_retry_backs_off_caps_and_paused_does_not_increment(self):
        digest = pathlib.Path(
            os.environ.get("KIANA_PUSH_DIGEST_SOURCE", pathlib.Path(__file__).parents[1] / "src/service/push/digest.rs")
        ).read_text()
        retry = (
            re.search(
                r'"(UPDATE \{\} SET inflight_until=\?\+min\(3600000,30000\*\(1 << min\(inflight_attempts\+1,7\)\)\).*?RETURNING endpoint,session_digest,\{\} AS trusted)"',
                digest,
            )
            .group(1)
            .replace("{}", "pm_push_device", 1)
            .replace("{}", "1", 1)
        )
        self.db.execute(
            "UPDATE pm_push_device SET expires_at=999999999,pause_until=0,inflight_ready=1,inflight_until=30100,inflight_attempts=0 WHERE session_digest='c'"
        )
        self.assertEqual(self.db.execute(retry, (30100, "desk", 30100, 30100, 30100)).fetchall(), [("mock-c", "c", 1)])
        self.assertEqual(
            self.db.execute(
                "SELECT inflight_attempts,inflight_until FROM pm_push_device WHERE session_digest='c'"
            ).fetchone(),
            (1, 90100),
        )
        self.assertEqual(self.db.execute(retry, (30101, "desk", 30101, 30101, 30101)).fetchall(), [])
        self.db.execute(
            "UPDATE pm_push_device SET inflight_attempts=7,inflight_until=100,pause_until=100000 WHERE session_digest='c'"
        )
        self.assertEqual(self.db.execute(retry, (500, "desk", 500, 500, 500)).fetchall(), [])
        self.assertEqual(
            self.db.execute("SELECT inflight_attempts FROM pm_push_device WHERE session_digest='c'").fetchone(), (7,)
        )
        self.db.execute("UPDATE pm_push_device SET pause_until=0,expires_at=999999999 WHERE session_digest='c'")
        self.assertEqual(self.db.execute(retry, (500, "desk", 500, 500, 500)).fetchall(), [("mock-c", "c", 1)])
        self.assertEqual(
            self.db.execute(
                "SELECT inflight_attempts,inflight_until FROM pm_push_device WHERE session_digest='c'"
            ).fetchone(),
            (7, 3600500),
        )

    def test_claim_retry_requires_matching_body_generation_and_attempt(self):
        digest = pathlib.Path(
            os.environ.get("KIANA_PUSH_DIGEST_SOURCE", pathlib.Path(__file__).parents[1] / "src/service/push/digest.rs")
        ).read_text()
        retry = (
            re.search(
                r'"(UPDATE \{\} SET inflight_body=\?,inflight_version=\?,inflight_until=\?,inflight_ready=\?,inflight_attempts=\?.*?RETURNING endpoint,session_digest,\{\} AS trusted)"',
                digest,
                re.S,
            )
            .group(1)
            .replace("{}", "pm_push_device", 1)
            .replace("{}", "1", 1)
        )
        self.db.execute(
            "UPDATE pm_push_device SET expires_at=999999999,pause_until=0,inflight_id='claim',inflight_body='old',inflight_version='old-v',inflight_attempts=2,inflight_until=100,notice_generation=3,quota_generation=4 WHERE session_digest='c'"
        )
        args = ("new", "new-v", 240100, 1, 3, "c", "desk", 100, 100, "claim", "old", "old-v", 3, 4, 2, 0, 100)
        self.assertEqual(self.db.execute(retry, args).fetchall(), [("mock-c", "c", 1)])
        self.assertEqual(self.db.execute(retry, args).fetchall(), [])
        self.assertEqual(
            self.db.execute(
                "SELECT inflight_body,inflight_attempts FROM pm_push_device WHERE session_digest='c'"
            ).fetchone(),
            ("new", 3),
        )

    def test_legacy_wake_refuses_to_consume_inflight(self):
        notices = (pathlib.Path(__file__).parents[1] / "src/service/notices.rs").read_text()
        self.assertIn("p.pause_until<=?3 AND p.inflight_id IS NULL", notices)
        self.assertIn("p.pause_until<=?3 AND p.inflight_id IS NULL", SOURCE)

    def test_quota_new_generation_without_duplicate_wake(self):
        gen = sql("UPDATE pm_push_device SET quota_generation=quota_generation+1")
        wake = sql("UPDATE pm_push_device SET quota_pending=1\n")
        self.db.execute("UPDATE pm_push_device SET pause_until=0 WHERE session_digest='c'")
        args = (100, "desk", "user", 100)
        self.db.execute(gen, args)
        self.assertEqual([row[0] for row in self.db.execute(wake, args).fetchall()], ["c", "d"])
        self.db.execute(gen, args)
        self.assertEqual(self.db.execute(wake, args).fetchall(), [])
        self.assertEqual(
            self.db.execute("SELECT quota_generation FROM pm_push_device WHERE session_digest='c'").fetchone(), (2,)
        )

    def test_pause_between_selection_and_send_records_for_resume(self):
        base = re.search(
            r'let\s+sql\s*=\s*format!\(\s*"(UPDATE \{\} SET \{update\} WHERE session_digest=\?1 AND endpoint=\?2.*?RETURNING pause_until)"',
            SOURCE,
            re.S,
        ).group(1)
        notice = base.replace("{}", "pm_push_device").replace(
            "{update}", "paused_notice_at=max(coalesce(paused_notice_at,0),?3)"
        )
        self.assertEqual(self.db.execute(notice, ("c", "mock-c", 125, 200)).fetchall(), [(500,)])
        self.assertEqual(
            self.db.execute("SELECT paused_notice_at FROM pm_push_device WHERE session_digest='c'").fetchone(), (125,)
        )
        self.assertEqual(self.db.execute(notice, ("d", "mock-d", 125, 200)).fetchall(), [])

    def test_resume_cas_keeps_same_time_and_flag_when_generations_advance(self):
        resume = sql("UPDATE pm_push_device SET\n                notice_at=")
        cleanup = re.search(
            r'"(UPDATE \{table\} SET paused_notice_at=NULL,paused_quota=0.*?\?5=0 OR paused_quota=0\))"', SOURCE, re.S
        ).group(1)
        legacy_notice = sql(
            "INSERT INTO notice_push_pending(session_digest,at_ms)\n                SELECT session_digest,paused_notice_at"
        )
        legacy_quota = sql("UPDATE model_quota_push SET pending=1 WHERE session_digest=?1 AND ?4=1")
        legacy_claim = sql("UPDATE pm_push SET paused_notice_at=NULL,paused_quota=0,")
        for table, sid in [("pm_push_device", "c"), ("pm_push", "a")]:
            for notice_generation, quota_generation in [(2, 1), (1, 2), (2, 2)]:
                self.db.execute(
                    f"UPDATE {table} SET pause_until=0,paused_notice_at=120,paused_quota=1,notice_generation=?,quota_generation=? WHERE session_digest=?",
                    (notice_generation, quota_generation, sid),
                )
                # New events can preserve both the timestamp and quota flag.
                stale = (sid, "desk", 1, 1, 200, 120, 1, 1, 1)
                if table == "pm_push_device":
                    self.assertEqual(self.db.execute(resume, stale).fetchall(), [])
                else:
                    self.db.execute(legacy_notice, stale)
                    self.db.execute(legacy_quota, stale)
                    self.assertEqual(self.db.execute(legacy_claim, stale).fetchall(), [])
                    self.assertIsNone(
                        self.db.execute("SELECT at_ms FROM notice_push_pending WHERE session_digest='a'").fetchone()
                    )
                    self.assertEqual(
                        self.db.execute("SELECT pending FROM model_quota_push WHERE session_digest='a'").fetchone(),
                        (0,),
                    )
                stale_cleanup = (sid, "desk", 200, 200, 0, 120, 1, 1, 1)
                self.db.execute(cleanup.replace("{table}", table), stale_cleanup)
                self.assertEqual(
                    self.db.execute(
                        f"SELECT paused_notice_at,paused_quota FROM {table} WHERE session_digest=?", (sid,)
                    ).fetchone(),
                    (120, 1),
                )

    def test_resume_claim_preserves_newer_alert_and_restores_once(self):
        self.db.execute(
            "UPDATE pm_push_device SET pause_until=0,paused_notice_at=120,paused_quota=1 WHERE session_digest='c'"
        )
        resume = sql("UPDATE pm_push_device SET\n                notice_at=")
        self.assertEqual(self.db.execute(resume, ("c", "desk", 1, 1, 200, 100, 1, 0, 0)).fetchall(), [])
        rows = self.db.execute(resume, ("c", "desk", 1, 1, 200, 120, 1, 0, 0)).fetchall()
        self.assertEqual(rows, [("c", "mock-c", 1)])
        self.assertEqual(self.db.execute(resume, ("c", "desk", 1, 1, 200, 120, 1, 0, 0)).fetchall(), [])
        self.assertEqual(
            self.db.execute(
                "SELECT notice_at,quota_pending,paused_notice_at,paused_quota FROM pm_push_device WHERE session_digest='c'"
            ).fetchone(),
            (120, 1, None, 0),
        )


if __name__ == "__main__":
    unittest.main()
