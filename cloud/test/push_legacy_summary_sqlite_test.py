"""Offline SQLite checks for version-bound legacy summary splitting."""

import json
import os
import pathlib
import re
import sqlite3
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
MIGRATIONS = pathlib.Path(os.environ.get("KIANA_MIGRATIONS_DIR", ROOT / "migrations"))
SOURCE = (ROOT / "src/service/push/device.rs").read_text()
SPLIT = SOURCE[SOURCE.index("pub(super) async fn advance_legacy_summary") : SOURCE.index("pub(super) async fn select(")]
ACK = SOURCE[SOURCE.index("pub(super) async fn ack_claim") : SOURCE.index("/// Split an old worker")]


def string(prefix, source=SPLIT):
    return re.search(r'"(' + re.escape(prefix) + r'[\s\S]*?)"', source).group(1)


def split_sqls(table):
    if table == "pm_push_device":
        alerts = [string("UPDATE pm_push_device SET\n          notice_at=CASE WHEN")]
        trusted = 1
    else:
        alerts = [
            string("DELETE FROM notice_push_pending WHERE session_digest=?1"),
            string("UPDATE model_quota_push SET pending=0 WHERE session_digest=?1"),
        ]
        trusted = 0
    assoc = string("UPDATE notice_push_deferred SET state='acknowledged'").replace("{}", table, 1)
    finish = string("UPDATE notice_delivery SET state='sent'").replace("{}", table, 1)
    split = string("UPDATE {} SET inflight_body=?7").replace("{}", table, 1)
    return alerts, assoc, finish, split, trusted


class SummaryTest(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.db.execute("PRAGMA foreign_keys=ON")
        for migration in sorted(MIGRATIONS.glob("*.sql")):
            self.db.executescript(migration.read_text())
        self.db.execute("INSERT INTO accounts(id,github_id,created_at) VALUES('a','gha',1)")
        self.db.execute("INSERT INTO browser_sessions(digest,account_id,expires_at) VALUES('legacy','a',10000)")
        self.db.execute(
            "INSERT INTO pm_push(session_digest,desk,endpoint,expires_at) VALUES('legacy','desk','mock-l',10000)"
        )
        self.db.execute(
            "INSERT INTO pm_push_device(session_digest,id,account_id,desk,name,platform,endpoint,created_at,last_used_at,expires_at) VALUES('trusted','id','a','desk','device','desktop','mock-t',1,1,10000)"
        )
        self.db.execute(
            "INSERT INTO notice_delivery(account_id,category,channel,closed_at,id,due_at) VALUES('a','action','push',1,'job',1)"
        )
        self.body = {
            "items": [{"kind": "approval", "ticketId": "x"}],
            "event": "approval",
            "urgent": "approval",
            "ticketId": "x",
            "test": True,
            "notice": True,
            "quota": True,
            "noticeGeneration": 1,
            "quotaGeneration": 1,
            "pauseSummary": {"a": "A", "b": "B"},
            "pauseLegacySummary": False,
            "heldItems": [{"kind": "review", "ticketId": "y"}],
            "heldSummary": {"c": "C"},
            "heldUntil": 400,
            "heldLegacy": True,
        }
        self.raw = json.dumps(self.body, separators=(",", ":"))
        self.summary = {
            **self.body,
            "items": [],
            "event": None,
            "urgent": None,
            "ticketId": None,
            "test": False,
            "notice": False,
            "quota": False,
            "deliveryCount": 2,
        }
        self.encoded = json.dumps(self.summary, separators=(",", ":"))
        self.db.commit()

    def tearDown(self):
        self.db.close()

    def seed(self, table, sid, trusted, notice_generation=1, quota_generation=1):
        self.db.execute(
            f'UPDATE {table} SET pause_until=0,inflight_id=\'claim\',inflight_body=?,inflight_version=\'version\',inflight_ready=0,notice_generation=?,quota_generation=?,items=\'[{{"kind":"review","ticketId":"new"}}]\' WHERE session_digest=?',
            (self.raw, notice_generation, quota_generation, sid),
        )
        if trusted:
            self.db.execute("UPDATE pm_push_device SET notice_at=100,quota_pending=1 WHERE session_digest=?", (sid,))
        else:
            self.db.execute("INSERT INTO notice_push_pending VALUES(?,100)", (sid,))
            self.db.execute("INSERT INTO model_quota_push(session_digest,opted_at,pending) VALUES(?,1,1)", (sid,))
        self.db.execute(
            "INSERT INTO notice_push_deferred(delivery_id,session_digest,trusted,generation,at_ms) VALUES('job',?,?,1,100)",
            (sid, trusted),
        )
        self.db.commit()

    def split(self, table, sid, claim="claim", version="version", raw=None, at=200):
        alerts, assoc, finish, split, trusted = split_sqls(table)
        raw = self.raw if raw is None else raw
        args = (sid, "desk", claim, at, raw, version)
        with self.db:
            for sql in alerts:
                self.db.execute(sql, args)
            self.db.execute(assoc, (*args, trusted))
            self.db.execute(finish, (*args, trusted))
            return self.db.execute(split, (*args, self.encoded, "new-version")).fetchall()

    def test_split_keeps_one_summary_held_and_concurrent_new_work(self):
        for table, sid, trusted in [("pm_push", "legacy", 0), ("pm_push_device", "trusted", 1)]:
            with self.subTest(table=table):
                self.seed(table, sid, trusted, notice_generation=2, quota_generation=2)
                self.assertEqual(self.split(table, sid), [(sid,)])
                row = self.db.execute(
                    f"SELECT inflight_id,inflight_body,inflight_version,inflight_ready,inflight_until,items FROM {table} WHERE session_digest=?",
                    (sid,),
                ).fetchone()
                self.assertEqual((row[0], row[2], row[3], row[4]), ("claim", "new-version", 1, 201))
                actual = json.loads(row[1])
                self.assertEqual((actual["event"], actual["items"], actual["deliveryCount"]), (None, [], 2))
                self.assertEqual(actual["heldSummary"], {"c": "C"})
                self.assertEqual(actual["heldItems"], [{"kind": "review", "ticketId": "y"}])
                self.assertEqual(json.loads(row[5]), [{"kind": "review", "ticketId": "new"}])
                if trusted:
                    self.assertEqual(
                        self.db.execute(
                            "SELECT notice_at,quota_pending FROM pm_push_device WHERE session_digest=?", (sid,)
                        ).fetchone(),
                        (100, 1),
                    )
                else:
                    self.assertEqual(
                        self.db.execute(
                            "SELECT at_ms FROM notice_push_pending WHERE session_digest=?", (sid,)
                        ).fetchone(),
                        (100,),
                    )
                self.assertEqual(self.split(table, sid), [])
                self.db.execute("DELETE FROM notice_push_deferred")

    def test_pause_claim_version_and_body_mismatch_do_not_consume(self):
        self.seed("pm_push_device", "trusted", 1)
        for claim, version, raw in [
            ("other", "version", self.raw),
            ("claim", "old-version", self.raw),
            ("claim", "version", "{}"),
        ]:
            self.assertEqual(self.split("pm_push_device", "trusted", claim, version, raw), [])
        self.db.execute("UPDATE pm_push_device SET pause_until=300 WHERE session_digest='trusted'")
        self.assertEqual(self.split("pm_push_device", "trusted"), [])
        self.assertEqual(
            self.db.execute(
                "SELECT inflight_body,notice_at,quota_pending FROM pm_push_device WHERE session_digest='trusted'"
            ).fetchone(),
            (self.raw, 100, 1),
        )
        self.assertEqual(self.db.execute("SELECT state FROM notice_push_deferred").fetchone(), ("pending",))

    def test_ack_requires_matching_claim_version_for_every_statement(self):
        self.seed("pm_push_device", "trusted", 1)
        alert = string("UPDATE pm_push_device SET\n          notice_at=CASE WHEN", ACK)
        assoc = string("UPDATE notice_push_deferred SET state='acknowledged'", ACK).replace("{}", "pm_push_device", 1)
        finish = string("UPDATE notice_delivery SET state='sent'", ACK).replace("TABLE_FINISH", "pm_push_device")
        final = (
            string("UPDATE TABLE_NAME SET", ACK)
            .replace("TABLE_NAME", "pm_push_device")
            .replace("ALERTS", "(quota_pending=1 OR notice_at>?6)")
        )

        def ack(version):
            args = ("trusted", "desk", "claim", 200, version, 1)
            with self.db:
                self.db.execute(alert, args)
                self.db.execute(assoc, args)
                self.db.execute(finish, args)
                return self.db.execute(final, args).fetchall()

        self.assertEqual(ack("old-version"), [])
        self.assertEqual(
            self.db.execute(
                "SELECT notice_at,quota_pending,inflight_id FROM pm_push_device WHERE session_digest='trusted'"
            ).fetchone(),
            (100, 1, "claim"),
        )
        self.assertEqual(self.db.execute("SELECT state FROM notice_push_deferred").fetchone(), ("pending",))
        self.assertEqual(ack("version"), [("trusted",)])
        self.assertEqual(
            self.db.execute(
                "SELECT notice_at,quota_pending,inflight_id,inflight_version FROM pm_push_device WHERE session_digest='trusted'"
            ).fetchone(),
            (None, 0, None, None),
        )
        self.assertEqual(self.db.execute("SELECT state FROM notice_push_deferred").fetchone(), ("acknowledged",))

    def test_alert_only_with_summary_can_split(self):
        self.body.update(items=[], event=None, test=False, notice=True, quota=False)
        self.raw = json.dumps(self.body, separators=(",", ":"))
        self.seed("pm_push_device", "trusted", 1)
        select = string("SELECT inflight_body FROM {}").replace("{}", "pm_push_device", 1).replace("{{}}", "{}")
        self.assertIsNotNone(self.db.execute(select, ("trusted", "desk", "claim", 200, "version")).fetchone())
        self.assertEqual(self.split("pm_push_device", "trusted"), [("trusted",)])

    def test_batch_failure_rolls_back_consumption(self):
        self.seed("pm_push_device", "trusted", 1)
        self.db.execute(
            "CREATE TRIGGER fail_split BEFORE UPDATE OF inflight_body ON pm_push_device BEGIN SELECT RAISE(ABORT,'forced'); END"
        )
        self.db.commit()
        with self.assertRaises(sqlite3.IntegrityError):
            self.split("pm_push_device", "trusted")
        self.assertEqual(
            self.db.execute(
                "SELECT notice_at,quota_pending,inflight_body FROM pm_push_device WHERE session_digest='trusted'"
            ).fetchone(),
            (100, 1, self.raw),
        )
        self.assertEqual(self.db.execute("SELECT state FROM notice_push_deferred").fetchone(), ("pending",))


if __name__ == "__main__":
    unittest.main()
