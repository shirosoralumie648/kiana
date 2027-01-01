"""在 SQLite 里直接执行 0025 迁移和推送模块里的真实 SQL。

这些测试不编译 Rust，只验证新表约束、级联关系和从 Rust 源提取出来的 SQL
语句语义，补上本地不能跑 wasm 集成测试的空缺。
"""
import json
import re
import sqlite3
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MIGRATIONS = ROOT / "migrations"
PUSH = ROOT / "src" / "service" / "push"
SERVICE = ROOT / "src" / "service"


def database():
    conn = sqlite3.connect(":memory:")
    conn.row_factory = sqlite3.Row
    conn.execute("PRAGMA foreign_keys = ON")
    for path in sorted(MIGRATIONS.glob("*.sql")):
        conn.executescript(path.read_text())
    return conn


def sql_of(path, start):
    """取出包含 start 的那条 Rust 字符串字面量（这些 SQL 里没有双引号）。"""
    source = path.read_text()
    index = source.index(start)
    begin = source.rfind('"', 0, index)
    end = source.index('"', index)
    return source[begin + 1:end]


def fill(template, *args, **named):
    """模拟 Rust format!：{{ / }} 转义，具名和位置占位符替换。"""
    out = template.replace("{{", "\x00").replace("}}", "\x01")
    for key, value in named.items():
        out = out.replace("{" + key + "}", value)
    for value in args:
        out = out.replace("{}", value, 1)
    return out.replace("\x00", "{").replace("\x01", "}")


def fragment(name):
    """取出 items.rs 里返回一段固定 SQL 的函数内容。"""
    source = (PUSH / "items.rs").read_text()
    match = re.search(r'fn ' + name + r'\(\) -> &\'static str \{\s*"(.*?)"\s*\}', source, re.S)
    assert match, "items.rs 里找不到 " + name
    return match.group(1)


def bounded_items(candidates, prior, items="items", overflow="item_overflow"):
    template = sql_of(PUSH / "items.rs", "{items}=(SELECT json_group_array")
    unique = fill(sql_of(PUSH / "items.rs", "SELECT value FROM ({candidates}) GROUP BY value"), candidates=candidates)
    return fill(template, items=items, overflow=overflow, prior=prior, unique=unique)


def waiting_items(incoming="?6"):
    candidates = sql_of(PUSH / "items.rs", "SELECT value,0 AS age,-CAST(key")
    return bounded_items(fill(candidates, incoming=incoming), "item_overflow")


def digest_items(table, trusted, deferred=False):
    part = "SELECT value,0 AS age,CAST(key AS INTEGER) AS position FROM json_each(deferred" if deferred else "SELECT json_object('kind','accepted','ticketId',value) AS value,0 AS age,0 AS position"
    start = "UPDATE {name} SET\n        inflight_attempts" if deferred else "UPDATE {name} SET event='accepted'"
    candidates = sql_of(PUSH / "digest.rs", part)
    return fill(sql_of(PUSH / "digest.rs", start), trusted, name=table,
                waiting=bounded_items(candidates, "item_overflow"))


def paused_items(incoming, overflow):
    template = sql_of(PUSH / "items.rs", "SELECT value,0 AS age,CAST(key AS INTEGER) AS position FROM json_each({incoming})")
    return bounded_items(fill(template, incoming=incoming), overflow, "paused_items", "paused_overflow")


def ack_items(table, device=PUSH / "device.rs"):
    template = sql_of(device, "UPDATE TABLE_NAME SET\n      RETRY_MERGE")
    candidates = sql_of(device, "SELECT value,0 AS age,CAST(key")
    legacy = sql_of(device, "(?9=1 AND coalesce(json_extract(inflight_body,'$.overflow')")
    alert_start = {
        "pm_push": "(EXISTS(SELECT 1 FROM model_quota_push q WHERE q.session_digest=pm_push.session_digest",
        "pm_push_device": "(quota_pending=1 OR coalesce(notice_at>",
    }[table]
    alerts = fill(sql_of(device, alert_start), floor="?6")
    fresh = fill(sql_of(device, "(items<>'[]' OR item_overflow=1 OR event"),
                 alerts=alerts, legacy_overflow=legacy)
    held = paused_items("coalesce(json_extract(inflight_body,'$.heldItems'),'[]')",
                        "max(paused_overflow,coalesce(json_extract(inflight_body,'$.heldOverflow'),0))")
    return (template.replace("TABLE_NAME", table).replace("FRESH", fresh).replace("HELD_MERGE", held)
            .replace("FAILED", "(?7<>'[]' OR ?8=1)")
            .replace("RETRY_MERGE", bounded_items(candidates, "max(item_overflow,?8,coalesce(" + legacy + ",0))")))


def item_key():
    return fragment("item_key")


def add_account(conn, account_id):
    conn.execute(
        "INSERT INTO accounts(id,github_id,created_at) VALUES (?,?,?)",
        (account_id, "gh-" + account_id, 1),
    )


def add_session(conn, digest, account_id, expires_at):
    conn.execute(
        "INSERT INTO browser_sessions(digest,account_id,expires_at) VALUES (?,?,?)",
        (digest, account_id, expires_at),
    )


def add_legacy(conn, sid, desk, endpoint, expires_at, account_id="acct-a", **extra):
    # 旧订阅外键指向登录会话；测试里按需补一条会话行。
    if conn.execute("SELECT 1 FROM browser_sessions WHERE digest=?", (sid,)).fetchone() is None:
        add_session(conn, sid, account_id, expires_at)
    values = {"session_digest": sid, "desk": desk, "endpoint": endpoint, "expires_at": expires_at}
    values.update(extra)
    conn.execute(
        "INSERT INTO pm_push({}) VALUES ({})".format(
            ",".join(values), ",".join("?" * len(values))
        ),
        tuple(values.values()),
    )


def add_device(conn, sid, device_id, account_id, desk, endpoint, expires_at, **extra):
    values = {
        "session_digest": sid,
        "id": device_id,
        "account_id": account_id,
        "desk": desk,
        "name": "手机",
        "platform": "ios",
        "endpoint": endpoint,
        "created_at": 10,
        "last_used_at": 10,
        "expires_at": expires_at,
    }
    values.update(extra)
    conn.execute(
        "INSERT INTO pm_push_device({}) VALUES ({})".format(
            ",".join(values), ",".join("?" * len(values))
        ),
        tuple(values.values()),
    )


class PushDeviceSchemaTest(unittest.TestCase):
    def test_retry_migration_preserves_existing_claims(self):
        conn = sqlite3.connect(":memory:")
        conn.row_factory = sqlite3.Row
        for path in sorted(MIGRATIONS.glob("*.sql")):
            if path.name >= "0032_push_retry.sql":
                break
            conn.executescript(path.read_text())
        add_account(conn, "acct-a")
        args = dict(inflight_id="claim", inflight_body="snapshot", inflight_version="version")
        add_legacy(conn, "legacy", "desk-a", "https://push.example/l", 1000, **args)
        add_device(conn, "device", "11111111-1111-4111-8111-111111111111", "acct-a", "desk-a", "https://push.example/d", 1000, **args)
        conn.executescript((MIGRATIONS / "0032_push_retry.sql").read_text())
        for table in ("pm_push", "pm_push_device"):
            row = conn.execute("SELECT inflight_id,inflight_body,inflight_version,inflight_retry FROM " + table).fetchone()
            self.assertEqual(tuple(row), ("claim", "snapshot", "version", 0))
            with self.assertRaises(sqlite3.IntegrityError):
                conn.execute("UPDATE " + table + " SET inflight_retry=2")
        conn.close()

    def test_schema_constraints_and_cascades(self):
        conn = database()
        add_account(conn, "acct-a")
        add_session(conn, "session-1", "acct-a", 100)
        add_legacy(conn, "session-1", "desk-a", "https://push.example/legacy", 100)
        add_device(
            conn, "token-digest-1", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", 10**12,
        )
        conn.execute(
            "INSERT INTO pm_push_preference(desk,account_id,updated_at) VALUES (?,?,?)",
            ("desk-a", "acct-a", 5),
        )

        legacy = conn.execute("SELECT * FROM pm_push WHERE session_digest='session-1'").fetchone()
        self.assertEqual(legacy["items"], "[]")
        self.assertEqual(legacy["resolved"], "{}")
        self.assertEqual(legacy["deferred"], "[]")
        self.assertEqual(legacy["failure_count"], 0)
        self.assertEqual(legacy["test_pending"], 0)

        # 浏览器登录会话过期/删除只级联旧订阅，常用设备继续保留。
        conn.execute("DELETE FROM browser_sessions WHERE digest='session-1'")
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push").fetchone()[0], 0)
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push_device").fetchone()[0], 1)
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push_preference").fetchone()[0], 1)

        # 删账号才清理常用设备和偏好。
        conn.execute("DELETE FROM accounts WHERE id='acct-a'")
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push_device").fetchone()[0], 0)
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push_preference").fetchone()[0], 0)

        # CHECK 约束。
        add_account(conn, "acct-b")
        for bad in (
            dict(platform="windows"),
            dict(test_pending=2),
            dict(event="bogus"),
            dict(urgent="accepted"),
            dict(combine=2),
        ):
            with self.subTest(device=bad):
                with self.assertRaises(sqlite3.IntegrityError):
                    add_device(
                        conn, "sid-" + str(len(str(bad))), "22222222-2222-4222-8222-222222222222",
                        "acct-b", "desk-b", "https://push.example/bad-" + str(len(str(bad))),
                        10**12, **bad,
                    )
        with self.assertRaises(sqlite3.IntegrityError):
            conn.execute(
                "INSERT INTO pm_push_preference(desk,account_id,quiet_start,updated_at) VALUES (?,?,?,?)",
                ("desk-x", "acct-b", 60, 1),
            )
        with self.assertRaises(sqlite3.IntegrityError):
            conn.execute(
                "INSERT INTO pm_push_preference(desk,account_id,quiet_start,quiet_end,updated_at) "
                "VALUES (?,?,?,?,?)",
                ("desk-y", "acct-b", 60, 60, 1),
            )
        with self.assertRaises(sqlite3.IntegrityError):
            conn.execute(
                "INSERT INTO pm_push_preference(desk,account_id,quiet_offset,updated_at) VALUES (?,?,?,?)",
                ("desk-z", "acct-b", 900, 1),
            )
        add_legacy(conn, "sid-legacy", "desk-b", "https://push.example/legacy-b", 10**12, account_id="acct-b")
        with self.assertRaises(sqlite3.IntegrityError):
            conn.execute("UPDATE pm_push SET test_pending=2 WHERE session_digest='sid-legacy'")

    def test_trusted_device_auth_survives_expired_login(self):
        conn = database()
        add_account(conn, "acct-a")
        # 7 天不打开网页：没有 browser_sessions 行，设备仍在有效期内。
        at = 7 * 24 * 60 * 60 * 1000
        add_device(
            conn, "token-digest", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", at + 1000,
        )
        sql = sql_of(SERVICE / "auth.rs", "SELECT account_id,'push:'||id")
        row = conn.execute(sql, ("token-digest", at)).fetchone()
        self.assertIsNotNone(row)
        self.assertEqual(row["account_id"], "acct-a")
        self.assertEqual(row["device_id"], "push:11111111-1111-4111-8111-111111111111")
        self.assertEqual(row["persistent"], 1)

        # 过期后不再认这个设备令牌。
        self.assertIsNone(conn.execute(sql, ("token-digest", at + 1000)).fetchone())
        self.assertIsNone(conn.execute(sql, ("wrong-digest", at)).fetchone())

        # 管理员禁用或账号正在删除时也不认。
        conn.execute(
            "INSERT INTO admin_account_controls(account_id,disabled) VALUES ('acct-a',1)"
        )
        self.assertIsNone(conn.execute(sql, ("token-digest", at)).fetchone())
        conn.execute("DELETE FROM admin_account_controls WHERE account_id='acct-a'")
        conn.execute(
            "INSERT INTO account_deletions(account_id,requested_at,due_at,started_at) "
            "VALUES ('acct-a',1,2,3)"
        )
        self.assertIsNone(conn.execute(sql, ("token-digest", at)).fetchone())
        conn.execute("UPDATE account_deletions SET started_at=NULL WHERE account_id='acct-a'")
        self.assertIsNotNone(conn.execute(sql, ("token-digest", at)).fetchone())

    def test_logout_removes_only_own_push_device(self):
        conn = database()
        add_account(conn, "acct-a")
        add_account(conn, "acct-b")
        add_device(
            conn, "push-a", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/a", 10**12,
        )
        add_device(
            conn, "push-b", "22222222-2222-4222-8222-222222222222",
            "acct-b", "desk-b", "https://push.example/b", 10**12,
        )
        sql = sql_of(SERVICE / "auth.rs", "DELETE FROM pm_push_device WHERE session_digest=? AND account_id=?")
        conn.execute(sql, ("push-a", "acct-b"))
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push_device").fetchone()[0], 2)
        conn.execute(sql, ("push-a", "acct-a"))
        rows = conn.execute("SELECT id FROM pm_push_device").fetchall()
        self.assertEqual([row["id"] for row in rows], ["22222222-2222-4222-8222-222222222222"])


class PushDeviceTrustTest(unittest.TestCase):
    def test_trust_does_not_replace_an_existing_subscription(self):
        conn = database()
        add_account(conn, "acct-a")
        add_account(conn, "acct-b")
        add_session(conn, "session-1", "acct-a", 1000)
        add_legacy(conn, "session-1", "desk-a", "https://push.example/old", 1000, pause_until=900)
        add_device(conn, "other", "other-device", "acct-b", "desk-b", "https://push.example/new", 1000)
        insert = sql_of(PUSH / "device.rs", "INSERT INTO pm_push_device")
        args = ("new-token", "new-device", "acct-a", "desk-a", "手机", "ios", "https://push.example/new", 100, 1000, "session-1")
        self.assertEqual(conn.execute(insert, args).fetchall(), [])
        self.assertEqual(conn.execute("SELECT pause_until FROM pm_push WHERE session_digest='session-1'").fetchone()[0], 900)
        self.assertEqual(conn.execute("SELECT account_id FROM pm_push_device WHERE session_digest='other'").fetchone()[0], "acct-b")

    def test_revoke_removes_target_and_writes_security_event(self):
        conn = database()
        add_account(conn, "acct-a")
        add_session(conn, "session-1", "acct-a", 1000)
        add_legacy(conn, "session-1", "desk-a", "https://push.example/same", 1000)
        add_device(
            conn, "token-a", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/same", 10**12,
            pending='{"h":"task-1"}', due_at=100,
        )
        lookup = sql_of(PUSH / "device.rs", "SELECT session_digest,endpoint FROM pm_push_device")
        row = conn.execute(lookup, ("11111111-1111-4111-8111-111111111111", "acct-a", "desk-a")).fetchone()
        self.assertEqual(row["session_digest"], "token-a")
        self.assertIsNone(
            conn.execute(lookup, ("11111111-1111-4111-8111-111111111111", "acct-b", "desk-a")).fetchone()
        )

        remove_device = sql_of(PUSH / "device.rs", "DELETE FROM pm_push_device WHERE id=? AND account_id=? AND session_digest=?")
        remove_legacy = sql_of(PUSH / "device.rs", "DELETE FROM pm_push WHERE desk=? AND endpoint=?")
        add_event = sql_of(
            PUSH / "device.rs",
            "INSERT INTO account_security_events(account_id,at_ms,kind,object_id)\n        VALUES",
        )
        conn.execute(remove_device, (row["id"] if "id" in row.keys() else "11111111-1111-4111-8111-111111111111", "acct-a", row["session_digest"]))
        conn.execute(remove_legacy, ("desk-a", row["endpoint"]))
        conn.execute(add_event, ("acct-a", 500, "push_revoked", "11111111-1111-4111-8111-111111111111"))

        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push_device").fetchone()[0], 0)
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push").fetchone()[0], 0)
        events = conn.execute("SELECT kind,object_id FROM account_security_events").fetchall()
        self.assertEqual([(e["kind"], e["object_id"]) for e in events], [("push_revoked", "11111111-1111-4111-8111-111111111111")])

        # 撤销后下一条通知的 RETURNING 不再包含这台设备。
        urgent = fill(
            sql_of(PUSH / "notify.rs", "UPDATE {} SET event=?,urgent=?,urgent_until=?,revision=?"),
            "pm_push_device", "1", waiting=waiting_items(),
        )
        rows = conn.execute(
            urgent, ("approval", "approval", 120100, 1, 30100, '[{"kind":"approval","ticketId":"task-2","requestId":"req-2"}]',
                     "task-2", "desk-a", 100, 1, 100),
        ).fetchall()
        self.assertEqual(rows, [])

    def test_list_hides_endpoint_and_token_and_skips_expired(self):
        conn = database()
        add_account(conn, "acct-a")
        add_account(conn, "acct-b")
        add_device(
            conn, "token-a", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/a", 10**12,
            last_delivered_at=700,
        )
        add_device(
            conn, "token-old", "22222222-2222-4222-8222-222222222222",
            "acct-a", "desk-a", "https://push.example/old", 50,
        )
        add_device(
            conn, "token-b", "33333333-3333-4333-8333-333333333333",
            "acct-b", "desk-b", "https://push.example/b", 10**12,
        )
        sql = sql_of(PUSH / "device.rs", "SELECT id,name,platform,created_at")
        rows = conn.execute(sql, ("acct-a", 100)).fetchall()
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["id"], "11111111-1111-4111-8111-111111111111")
        self.assertEqual(rows[0]["last_delivered_at"], 700)
        self.assertNotIn("endpoint", rows[0].keys())
        self.assertNotIn("session_digest", rows[0].keys())
        self.assertNotIn("token", rows[0].keys())


class PushItemsSqlTest(unittest.TestCase):
    def test_resolved_patch_merges_and_expires_after_a_day(self):
        conn = database()
        add_account(conn, "acct-a")
        add_legacy(conn, "sid", "desk-a", "https://push.example/a", 10**12)
        add_device(
            conn, "sid-d", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/d", 10**12,
        )
        sql = fill(sql_of(PUSH / "items.rs", "UPDATE {} SET resolved=CASE"), "pm_push_device", keep=item_key())
        day = 24 * 60 * 60 * 1000
        first = '{"approval:t1:r1":{"kind":"approval","ticketId":"t1","requestId":"r1"}}'
        second = '{"review:t2":{"kind":"review","ticketId":"t2"}}'
        conn.execute(sql, (1000 - day, first, first, 1000, first, "desk-a", 1000))
        row = conn.execute("SELECT resolved,resolved_at FROM pm_push_device").fetchone()
        self.assertEqual(row["resolved_at"], 1000)
        self.assertEqual(set(eval_json(row["resolved"])), {"approval:t1:r1"})

        conn.execute(sql, (2000 - day, second, second, 2000, second, "desk-a", 2000))
        row = conn.execute("SELECT resolved,resolved_at FROM pm_push_device").fetchone()
        self.assertEqual(set(eval_json(row["resolved"])), {"approval:t1:r1", "review:t2"})
        self.assertEqual(row["resolved_at"], 2000)

        # 超过 24 小时重新开始，只保留这一次的已处理项。
        conn.execute(sql, (2000 + day + 1 - day, second, second, 2000 + day + 1, second, "desk-a", 2000 + day + 1))
        row = conn.execute("SELECT resolved,resolved_at FROM pm_push_device").fetchone()
        self.assertEqual(set(eval_json(row["resolved"])), {"review:t2"})
        self.assertEqual(row["resolved_at"], 2000 + day + 1)

        # 过期设备不更新。
        conn.execute("UPDATE pm_push_device SET resolved='{}',resolved_at=0")
        conn.execute(sql, (0, first, first, 10**13, first, "desk-a", 10**13))
        self.assertEqual(conn.execute("SELECT resolved FROM pm_push_device").fetchone()["resolved"], "{}")

    def test_resolving_one_approval_instance_preserves_other_instances(self):
        for table in ("pm_push", "pm_push_device"):
            with self.subTest(table=table):
                conn = database()
                add_account(conn, "acct-a")
                legacy = {"kind": "approval", "ticketId": "task", "requestId": "ask"}
                earlier = {**legacy, "instanceId": "earlier"}
                newer = {**legacy, "instanceId": "newer"}
                initial = dict(items=json.dumps([legacy, earlier, newer]), deferred_until=200,
                               deferred=json.dumps({"urgent": "approval", "items": [legacy, earlier, newer]}))
                if table == "pm_push":
                    add_legacy(conn, "sid", "desk-a", "https://push.example/l", 1000, **initial)
                else:
                    add_device(conn, "sid", "device", "acct-a", "desk-a", "https://push.example/d", 1000, **initial)
                store = fill(sql_of(PUSH / "items.rs", "UPDATE {} SET resolved=CASE"), table, keep=item_key())
                prune = fill(sql_of(PUSH / "items.rs", "UPDATE {} SET deferred=json_set"), table, keep=item_key())
                patch = {"approval:task:ask": legacy, "approval:task:ask:earlier": earlier}
                raw = json.dumps(patch)
                keys = json.dumps(list(patch))
                conn.execute(store, (0, raw, raw, 100, raw, "desk-a", 100))
                conn.execute(prune, (keys, keys, keys, "desk-a", 100))
                row = conn.execute("SELECT items,deferred,resolved FROM " + table).fetchone()
                self.assertEqual(eval_json(row["items"]), [newer])
                self.assertEqual(eval_json(row["deferred"])["items"], [newer])
                self.assertEqual(eval_json(row["resolved"]), patch)
                conn.close()

    def test_prune_deferred_removes_resolved_items_and_clears_empty(self):
        conn = database()
        add_account(conn, "acct-a")
        deferred = (
            '{"urgent":"approval","items":['
            '{"kind":"approval","ticketId":"t1","requestId":"r1"},'
            '{"kind":"review","ticketId":"t2"}]}'
        )
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/a", 10**12,
            deferred=deferred, deferred_until=5000,
        )
        add_legacy(
            conn, "other", "desk-b", "https://push.example/b", 10**12,
            deferred=deferred, deferred_until=5000,
        )
        key = item_key()
        prune = fill(sql_of(PUSH / "items.rs", "UPDATE {} SET deferred=json_set"), "pm_push_device", keep=key)
        clear = fill(sql_of(PUSH / "items.rs", "UPDATE {} SET deferred='[]'"), "pm_push_device")
        keys = '["approval:t1:r1"]'
        conn.execute(prune, (keys, keys, keys, "desk-a", 1000))
        row = conn.execute("SELECT deferred,deferred_until FROM pm_push_device").fetchone()
        parsed = eval_json(row["deferred"])
        self.assertEqual(parsed["urgent"], "review")
        self.assertEqual([i["ticketId"] for i in parsed["items"]], ["t2"])
        self.assertEqual(row["deferred_until"], 5000)
        # 其他 desk 不受影响。
        other = conn.execute("SELECT deferred FROM pm_push WHERE desk='desk-b'").fetchone()
        self.assertEqual(len(eval_json(other["deferred"])["items"]), 2)

        keys = '["review:t2"]'
        conn.execute(prune, (keys, keys, keys, "desk-a", 1000))
        conn.execute(clear, ("desk-a", 1000))
        row = conn.execute("SELECT deferred,deferred_until FROM pm_push_device").fetchone()
        self.assertEqual(row["deferred"], "[]")
        self.assertIsNone(row["deferred_until"])

    def test_prune_deferred_keeps_approval_priority_and_expiry_guard(self):
        conn = database()
        add_account(conn, "acct-a")
        deferred = (
            '{"urgent":"approval","items":['
            '{"kind":"approval","ticketId":"t1","requestId":"r1"},'
            '{"kind":"review","ticketId":"t2"}]}'
        )
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/a", 10**12,
            deferred=deferred, deferred_until=5000,
        )
        key = item_key()
        prune = fill(sql_of(PUSH / "items.rs", "UPDATE {} SET deferred=json_set"), "pm_push_device", keep=key)
        keys = '["review:t2"]'
        conn.execute(prune, (keys, keys, keys, "desk-a", 1000))
        parsed = eval_json(conn.execute("SELECT deferred FROM pm_push_device").fetchone()["deferred"])
        self.assertEqual(parsed["urgent"], "approval")
        self.assertEqual([i["ticketId"] for i in parsed["items"]], ["t1"])

        # 设备过期后不再处理延迟项。
        conn.execute(
            "UPDATE pm_push_device SET deferred=?,deferred_until=5000",
            (deferred,),
        )
        keys = '["approval:t1:r1"]'
        conn.execute(prune, (keys, keys, keys, "desk-a", 10**13))
        self.assertEqual(
            len(eval_json(conn.execute("SELECT deferred FROM pm_push_device").fetchone()["deferred"])["items"]),
            2,
        )

    def test_clear_resolved_clears_urgent_for_finished_work(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/a", 10**12,
            event="approval", urgent="approval", urgent_until=999, revision=5,
        )
        sql = fill(sql_of(PUSH / "items.rs", "UPDATE {} SET event=CASE WHEN event=urgent"), "pm_push_device")
        # 仍有待审批（waiting=1）时不清审批提醒。
        conn.execute(sql, ("desk-a", 6, 1, 0))
        row = conn.execute("SELECT event,urgent,urgent_until FROM pm_push_device").fetchone()
        self.assertEqual((row["event"], row["urgent"], row["urgent_until"]), ("approval", "approval", 999))
        # 审批处理完（waiting=0）后清掉 urgent 和 event。
        conn.execute(sql, ("desk-a", 6, 0, 0))
        row = conn.execute("SELECT event,urgent,urgent_until FROM pm_push_device").fetchone()
        self.assertEqual((row["event"], row["urgent"], row["urgent_until"]), (None, None, 0))
        # revision 不早于 after.revision 的行不动。
        conn.execute("UPDATE pm_push_device SET event='review',urgent='review',urgent_until=999,revision=6")
        conn.execute(sql, ("desk-a", 6, 1, 0))
        row = conn.execute("SELECT event,urgent FROM pm_push_device").fetchone()
        self.assertEqual((row["event"], row["urgent"]), ("review", "review"))


def eval_json(raw):
    import json
    return json.loads(raw)


class PushDigestSqlTest(unittest.TestCase):
    def test_queue_only_combines_or_holds(self):
        conn = database()
        add_account(conn, "acct-a")
        add_legacy(conn, "sid", "desk-a", "https://push.example/a", 1000, revision=0)
        sql = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET pending=json_patch"), "pm_push")
        patch = '{"h1":"task-1"}'

        # combine=0 且没有 hold：不排队（保持立即提醒语义）。
        conn.execute(sql, (patch, 120, 0, 0, 1, "desk-a", 100, 1, 100, 0, 100))
        row = conn.execute("SELECT pending,due_at,revision FROM pm_push").fetchone()
        self.assertEqual((row["pending"], row["due_at"], row["revision"]), ("{}", None, 0))

        # combine=1：合并 pending，更新 revision。
        conn.execute("UPDATE pm_push SET combine=1")
        conn.execute(sql, (patch, 120, 0, 0, 1, "desk-a", 100, 1, 100, 0, 100))
        row = conn.execute("SELECT pending,due_at,revision FROM pm_push").fetchone()
        self.assertEqual(eval_json(row["pending"]), {"h1": "task-1"})
        self.assertEqual(row["due_at"], 120)
        self.assertEqual(row["revision"], 1)

        # 再来一个任务：json_patch 合并，due_at 保持原截止时间。
        patch2 = '{"h2":"task-2"}'
        conn.execute(sql, (patch2, 150, 0, 0, 2, "desk-a", 110, 2, 110, 0, 110))
        row = conn.execute("SELECT pending,due_at,revision FROM pm_push").fetchone()
        self.assertEqual(eval_json(row["pending"]), {"h1": "task-1", "h2": "task-2"})
        self.assertEqual(row["due_at"], 120)
        self.assertEqual(row["revision"], 2)

        # hold 大于当前时间（免打扰）：即使 combine=0 也排队并至少延到 hold。
        conn.execute("UPDATE pm_push SET combine=0,hold_until=0,pending='{}',due_at=NULL,revision=0")
        conn.execute(sql, (patch, 120, 500, 0, 1, "desk-a", 100, 1, 100, 500, 100))
        row = conn.execute("SELECT pending,hold_until,due_at,revision FROM pm_push").fetchone()
        self.assertEqual(eval_json(row["pending"]), {"h1": "task-1"})
        self.assertEqual(row["hold_until"], 0)
        self.assertEqual(row["due_at"], 500)
        self.assertEqual(row["revision"], 1)

        # 同一 revision 已有加急审批时，不提前改写 revision。
        conn.execute("UPDATE pm_push SET combine=0,hold_until=0,pending='{}',due_at=NULL,revision=0")
        conn.execute(sql, (patch, 120, 500, 1, 1, "desk-a", 100, 1, 100, 500, 100))
        row = conn.execute("SELECT revision,due_at FROM pm_push").fetchone()
        self.assertEqual((row["revision"], row["due_at"]), (0, 500))

        # 旧 revision 或过期设备不更新。
        conn.execute("UPDATE pm_push SET revision=1,combine=1,due_at=NULL,pending='{}'")
        conn.execute(sql, (patch, 120, 0, 0, 1, "desk-a", 100, 1, 100, 0, 100))
        self.assertEqual(conn.execute("SELECT pending FROM pm_push").fetchone()["pending"], "{}")
        conn.execute("UPDATE pm_push SET revision=0,expires_at=50")
        conn.execute(sql, (patch, 120, 0, 0, 1, "desk-a", 100, 1, 100, 0, 100))
        self.assertEqual(conn.execute("SELECT pending FROM pm_push").fetchone()["pending"], "{}")

    def test_quiet_batch_does_not_delay_later_immediate_delivery(self):
        conn = database()
        add_account(conn, "acct-a")
        add_account(conn, "acct-b")
        add_legacy(conn, "legacy", "desk-a", "https://push.example/legacy", 1000)
        for sid, desk, account, combine, hold in (
            ("phone", "desk-a", "acct-a", 0, 0),
            ("digest", "desk-a", "acct-a", 1, 0),
            ("later", "desk-a", "acct-a", 0, 700),
            ("other", "desk-b", "acct-b", 0, 0),
        ):
            add_device(conn, sid, sid, account, desk, "https://push.example/" + sid,
                       1000, combine=combine, hold_until=hold)

        queue_template = sql_of(PUSH / "digest.rs", "UPDATE {} SET pending=json_patch")
        immediate_template = sql_of(PUSH / "notify.rs", "UPDATE {} SET event='accepted',revision=?")
        for table, trusted in (("pm_push", "0"), ("pm_push_device", "1")):
            queue = fill(queue_template, table)
            immediate = fill(immediate_template, table, trusted, waiting=waiting_items("?4"))
            flush = digest_items(table, trusted)
            # A enters during quiet hours. The user's Later value is preserved.
            conn.execute(queue, ('{"a":"A"}', 120, 500, 0, 1, "desk-a", 100, 1, 100, 500, 100))
            # Quiet is now disabled: B wakes immediate devices; digest/later stay queued.
            conn.execute(queue, ('{"b":"B"}', 150, 0, 0, 2, "desk-a", 110, 2, 110, 0, 110))
            wakes = conn.execute(immediate, (2, 1, 30110, '[{"kind":"accepted","ticketId":"B"}]',
                                            "B", "desk-a", 110, 2, 110, 110)).fetchall()
            self.assertEqual({row["session_digest"] for row in wakes},
                             {"legacy"} if table == "pm_push" else {"phone"})
            # The old batch is still due only once, and immediate B is not in it.
            due = conn.execute(flush, (30500, "desk-a", 500, 500, 500)).fetchall()
            self.assertEqual({row["session_digest"] for row in due},
                             {"legacy"} if table == "pm_push" else {"phone", "digest"})
            self.assertEqual(conn.execute(flush, (30500, "desk-a", 500, 500, 500)).fetchall(), [])
            if table == "pm_push_device":
                rows = {row["session_digest"]: row for row in conn.execute(
                    "SELECT session_digest,pending,items,hold_until FROM pm_push_device")}
                self.assertEqual(eval_json(rows["phone"]["pending"]), {})
                self.assertEqual({x["ticketId"] for x in eval_json(rows["phone"]["items"])}, {"A", "B"})
                self.assertEqual(eval_json(rows["later"]["pending"]), {"a": "A", "b": "B"})
                self.assertEqual(rows["later"]["hold_until"], 700)
                self.assertEqual(eval_json(rows["other"]["pending"]), {})
                self.assertEqual(len(conn.execute(flush, (30700, "desk-a", 700, 700, 700)).fetchall()), 1)
                self.assertEqual(conn.execute(flush, (30700, "desk-a", 700, 700, 700)).fetchall(), [])

    def test_flush_merges_deferred_and_pending(self):
        conn = database()
        add_account(conn, "acct-a")
        add_legacy(
            conn, "sid", "desk-a", "https://push.example/legacy", 1000,
            deferred='[]', deferred_until=None, pending='{"h1":true}', due_at=400,
        )
        add_device(
            conn, "sid-d", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", 1000,
            deferred=(
                '{"urgent":"approval","items":['
                '{"kind":"approval","ticketId":"task-a","requestId":"req-a"}]}'
            ),
            deferred_until=500, pending='{"h2":"task-b"}', due_at=400,
            event="review", urgent="review", urgent_until=999, delivered_count=4,
        )
        device_sql = digest_items("pm_push_device", "1", deferred=True)
        rows = conn.execute(
            device_sql, (30500, 500 + 120000, 500, 500, 500, 500, 500, 500, 500, 500, "desk-a", 500, "sid-d", '{"urgent":"approval","items":[{"kind":"approval","ticketId":"task-a","requestId":"req-a"}]}')
        ).fetchall()
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["endpoint"], "https://push.example/device")
        self.assertEqual(rows[0]["session_digest"], "sid-d")
        self.assertEqual(rows[0]["trusted"], 1)
        row = conn.execute("SELECT * FROM pm_push_device").fetchone()
        self.assertEqual((row["event"], row["urgent"], row["urgent_until"]), ("approval", "approval", 500 + 120000))
        items = eval_json(row["items"])
        self.assertEqual([(i["kind"], i["ticketId"]) for i in items], [("approval", "task-a"), ("accepted", "task-b")])
        self.assertEqual(row["delivered_count"], 1)
        self.assertEqual(row["pending"], "{}")
        self.assertIsNone(row["due_at"])
        self.assertEqual(row["deferred"], "[]")
        self.assertIsNone(row["deferred_until"])

        # 旧数据的 pending 值是 true：计入 delivered_count，但不进入 items。
        # 该行没有 deferred_until，不会被 deferred 分支处理，改用 pending_sql 验证。
        pending = digest_items("pm_push", "0")
        rows = conn.execute(pending, (30500, "desk-a", 500, 500, 500)).fetchall()
        self.assertEqual(len(rows), 1)
        row = conn.execute("SELECT * FROM pm_push").fetchone()
        self.assertEqual(row["event"], "accepted")
        self.assertIsNone(row["due_at"])
        self.assertEqual(row["delivered_count"], 1)
        self.assertEqual(row["items"], "[]")
        self.assertEqual(row["pending"], "{}")

    def test_flush_defers_when_due_later(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", 1000,
            deferred='{"urgent":"review","items":[{"kind":"review","ticketId":"task-a"}]}',
            deferred_until=500, pending='{"h1":"task-b"}', due_at=600,
            delivered_count=2,
        )
        sql = digest_items("pm_push_device", "1", deferred=True)
        rows = conn.execute(sql, (30500, 500 + 120000, 500, 500, 500, 500, 500, 500, 500, 500, "desk-a", 500, "sid", '{"urgent":"review","items":[{"kind":"review","ticketId":"task-a"}]}')).fetchall()
        self.assertEqual(len(rows), 1)
        row = conn.execute("SELECT * FROM pm_push_device").fetchone()
        items = eval_json(row["items"])
        self.assertEqual([(i["kind"], i["ticketId"]) for i in items], [("review", "task-a")])
        self.assertEqual(row["delivered_count"], 2)
        self.assertEqual(eval_json(row["pending"]), {"h1": "task-b"})
        self.assertEqual(row["due_at"], 600)
        self.assertEqual(row["deferred"], "[]")
        self.assertIsNone(row["deferred_until"])

        # deferred_until 还没到或设备已过期时不处理。
        add_device(
            conn, "sid-2", "22222222-2222-4222-8222-222222222222",
            "acct-a", "desk-a", "https://push.example/other", 1000,
            deferred='{"urgent":"review","items":[]}', deferred_until=700,
        )
        rows = conn.execute(sql, (30500, 500 + 120000, 500, 500, 500, 500, 500, 500, 500, 500, "desk-a", 500, "sid", '{"urgent":"review","items":[{"kind":"review","ticketId":"task-a"}]}')).fetchall()
        self.assertEqual(rows, [])
        rows = conn.execute(sql, (30500, 500 + 120000, 500, 500, 500, 500, 500, 500, 500, 2000, "desk-a", 500, "sid", '{"urgent":"review","items":[{"kind":"review","ticketId":"task-a"}]}')).fetchall()
        self.assertEqual(rows, [])

    def test_pending_sql_counts_and_ignores_non_text_values(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", 1000,
            pending='{"h1":"task-1","h2":"task-2","h3":true}', due_at=500,
        )
        sql = digest_items("pm_push_device", "1")
        rows = conn.execute(sql, (30500, "desk-a", 500, 500, 500)).fetchall()
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["digest_only"], 1)
        row = conn.execute("SELECT * FROM pm_push_device").fetchone()
        self.assertEqual(row["event"], "accepted")
        self.assertEqual(row["delivered_count"], 3)
        self.assertEqual(
            [(i["kind"], i["ticketId"]) for i in eval_json(row["items"])],
            [("accepted", "task-1"), ("accepted", "task-2")],
        )
        self.assertEqual(row["pending"], "{}")
        self.assertIsNone(row["due_at"])
        # The digest has a separate durable transport record; browser ACK
        # retry state is not evidence that a push provider received it.
        self.assertEqual((row["inflight_ready"], row["inflight_until"]), (0, 0))
        batch = conn.execute("SELECT scope,state,attempt FROM pm_push_digest_transport").fetchone()
        self.assertEqual(eval_json(batch["scope"]), {"h1": "task-1", "h2": "task-2", "h3": True})
        self.assertEqual((batch["state"], batch["attempt"]), ("queued", 0))

    def test_pause_blocks_due_and_resumes_once_without_changing_later(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(conn, "computer", "11111111-1111-4111-8111-111111111111",
                   "acct-a", "desk-a", "https://push.example/computer", 1000,
                   pause_until=500, pending='{"h":"task"}', due_at=200, hold_until=300)
        add_device(conn, "phone", "22222222-2222-4222-8222-222222222222",
                   "acct-a", "desk-a", "https://push.example/phone", 1000,
                   pending='{"h":"task"}', due_at=200)
        sql = digest_items("pm_push_device", "1")
        rows = conn.execute(sql, (30200, "desk-a", 200, 200, 200)).fetchall()
        self.assertEqual([row["session_digest"] for row in rows], ["phone"])
        row = conn.execute("SELECT pending,hold_until FROM pm_push_device WHERE session_digest='computer'").fetchone()
        self.assertEqual((row["pending"], row["hold_until"]), ('{"h":"task"}', 300))
        rows = conn.execute(sql, (30500, "desk-a", 500, 500, 500)).fetchall()
        self.assertEqual([row["session_digest"] for row in rows], ["computer"])
        self.assertEqual(conn.execute(sql, (30500, "desk-a", 500, 500, 500)).fetchall(), [])

    def test_paused_due_batch_moves_to_filterable_queue_once(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(conn, "computer", "11111111-1111-4111-8111-111111111111",
                   "acct-a", "desk-a", "https://push.example/computer", 1000,
                   pause_recover=1, pending='{"h1":"task-1","h2":"task-2"}', due_at=200,
                   paused_pending='{"later":"task-3"}', pause_retry_at=700)
        sql = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET pause_due=(SELECT json_group_object"), "pm_push_device")
        self.assertEqual(conn.execute(sql, (200, "desk-a", 200, 200, 200)).rowcount, 1)
        row = conn.execute("SELECT items,paused_pending,pause_retry_at,pause_due,pause_due_retry_at,pause_recover FROM pm_push_device").fetchone()
        self.assertEqual(eval_json(row["items"]), [])
        self.assertEqual(eval_json(row["pause_due"]), {"h1":"task-1", "h2":"task-2"})
        self.assertEqual(eval_json(row["paused_pending"]), {"later":"task-3"})
        self.assertEqual((row["pause_due_retry_at"], row["pause_retry_at"]), (200, 700))
        self.assertEqual(row["pause_recover"], 0)
        self.assertEqual(conn.execute(sql, (200, "desk-a", 200, 200, 200)).rowcount, 0)

    def test_held_claim_merge_preserves_concurrent_new_backlog(self):
        conn = database()
        add_account(conn, "acct-a")
        backlog = json.dumps([{"kind": "review", "ticketId": f"old-{i}"} for i in range(20)])
        add_device(conn, "computer", "11111111-1111-4111-8111-111111111111",
                   "acct-a", "desk-a", "https://push.example/computer", 1000,
                   paused_pending='{"new":"new-task"}', paused_items=backlog, inflight_id="claim", inflight_body="snapshot")
        sql = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET {parked}"), "pm_push_device",
                   parked=paused_items("?1", "max(paused_overflow,?19)"))
        args = ('[{"kind":"review","ticketId":"held"}]', '{"old":"old-task"}', 1, 400, 0, 0, 0, 0, 30200, 0,
                "computer", "desk-a", 200, "claim")
        self.assertEqual(conn.execute(sql, (*args, "stale", None, 0, 0, 0)).rowcount, 0)
        self.assertEqual(conn.execute(sql, (*args, "snapshot", None, 0, 0, 0)).rowcount, 1)
        row = conn.execute("SELECT paused_items,paused_pending,pause_retry_at,inflight_id,inflight_version,paused_overflow FROM pm_push_device").fetchone()
        self.assertEqual(eval_json(row["paused_pending"]), {"old":"old-task", "new":"new-task"})
        self.assertEqual([item["ticketId"] for item in eval_json(row["paused_items"])],
                         ["held"] + [f"old-{i}" for i in range(19)])
        self.assertEqual(row["pause_retry_at"], 400)
        self.assertEqual(row["paused_overflow"], 1)
        self.assertIsNone(row["inflight_id"])
        self.assertIsNone(row["inflight_version"])

    def test_resuming_named_deliveries_does_not_create_a_category_wake(self):
        summary = '{"a":"A","b":"B"}'
        path = PUSH / "digest.rs"
        candidates = sql_of(path, "SELECT value,0 AS age,CAST(key AS INTEGER) AS position FROM json_each(CASE WHEN")
        for table, trusted in (("pm_push", "0"), ("pm_push_device", "1")):
            with self.subTest(table=table):
                conn = database()
                add_account(conn, "acct-a")
                if table == "pm_push":
                    add_legacy(conn, "sid", "desk-a", "https://push.example/a", 1000, paused_pending=summary)
                else:
                    add_device(conn, "sid", "device", "acct-a", "desk-a", "https://push.example/a", 1000, paused_pending=summary)
                fresh = fill(sql_of(path, "UPDATE {} SET paused_items=?1,paused_pending=?2"), table, trusted,
                             waiting=bounded_items(candidates, "max(item_overflow,?28)"))
                missing = fill(sql_of(path, "SELECT json_group_object(j.key,j.value) FROM json_each(?4)"), trusted, table, table)
                due = fill(sql_of(path, "UPDATE {} SET pause_due=?,pause_due_retry_at=?,pause_legacy_summary=?"), table, trusted, missing=missing)
                args = ("[]", "{}", 0, summary, 1, 1, 30500, 0, "accepted", 1, "accepted", "accepted",
                        1, "accepted", 120500, 1, "[]", 0, 0, "sid", "desk-a", 500, 500, 0, "[]", summary, 0, 0, 0)
                rows = conn.execute(fresh, args).fetchall()
                self.assertEqual(len(rows), 1)
                self.assertEqual(rows[0]["digest_only"], 1)
                query = "SELECT event,pause_summary,inflight_ready FROM " + table
                self.assertEqual(tuple(conn.execute(query).fetchone()), (None, summary, 0))
                self.assertIn(summary, [row[0] for row in conn.execute("SELECT scope FROM pm_push_digest_transport WHERE trusted=? AND session_digest='sid' AND state='queued'", (trusted,))])
                conn.execute("UPDATE " + table + " SET pause_summary='{}',pause_due=?,inflight_ready=0", (summary,))
                rows = conn.execute(due, ("{}", 0, 0, summary, 1, 1, 30500,
                                          "sid", "desk-a", 500, 500, summary, 0)).fetchall()
                self.assertEqual(len(rows), 1)
                self.assertEqual(rows[0]["digest_only"], 1)
                self.assertEqual(tuple(conn.execute(query).fetchone()), (None, summary, 0))
                self.assertIn(summary, [row[0] for row in conn.execute("SELECT scope FROM pm_push_digest_transport WHERE trusted=? AND session_digest='sid' AND state='queued'", (trusted,))])
                conn.execute("UPDATE " + table + " SET event='accepted',delivered_count=3,paused_pending=?", (summary,))
                self.assertEqual(len(conn.execute(fresh, args).fetchall()), 1)
                row = conn.execute("SELECT event,delivered_count,pause_summary FROM " + table).fetchone()
                self.assertEqual(tuple(row), ("accepted", 3, summary))
                conn.close()

    def test_resuming_held_overflow_creates_one_ready_wake(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(conn, "computer", "11111111-1111-4111-8111-111111111111",
                   "acct-a", "desk-a", "https://push.example/computer", 1000,
                   paused_overflow=1, pause_until=500, pause_retry_at=400)
        path = PUSH / "digest.rs"
        candidates = sql_of(path, "SELECT value,0 AS age,CAST(key AS INTEGER) AS position FROM json_each(CASE WHEN")
        sql = fill(sql_of(path, "UPDATE {} SET paused_items=?1,paused_pending=?2"), "pm_push_device", "1",
                   waiting=bounded_items(candidates, "max(item_overflow,?28)"))
        args = ("[]", "{}", 0, "{}", 1, 1, 30500, 0, "accepted", 0, "accepted",
                "accepted", 0, "accepted", 120500, 0, "[]", 0, 0, "computer", "desk-a",
                500, 500, 400, "[]", "{}", 0, 1, 1)
        self.assertEqual(conn.execute(sql, (*args[:21], 499, 499, *args[23:])).fetchall(), [])
        self.assertEqual(len(conn.execute(sql, args).fetchall()), 1)
        self.assertEqual(conn.execute(sql, args).fetchall(), [])
        row = conn.execute("SELECT item_overflow,paused_overflow,inflight_ready,event FROM pm_push_device").fetchone()
        self.assertEqual(tuple(row), (1, 0, 1, None))

    def test_retiring_old_claim_rearms_newer_alert(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(conn, "computer", "11111111-1111-4111-8111-111111111111",
                   "acct-a", "desk-a", "https://push.example/computer", 1000,
                   inflight_id="old", inflight_body="snapshot", notice_generation=2)
        sql = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET {parked}"), "pm_push_device",
                   parked=paused_items("?1", "max(paused_overflow,?19)"))
        # Generation CAS must not retire a snapshot read before a newer alert.
        args = ('[]', '{}', 0, 0, 0, 0, 0, 1, 30200, 1, "computer", "desk-a", 200, "old", "snapshot")
        self.assertEqual(conn.execute(sql, (*args, None, 1, 0, 0)).rowcount, 0)
        self.assertEqual(conn.execute(sql, (*args, None, 2, 0, 0)).rowcount, 1)
        row = conn.execute("SELECT inflight_id,inflight_ready,inflight_until FROM pm_push_device").fetchone()
        self.assertIsNone(row["inflight_id"])
        self.assertEqual((row["inflight_ready"], row["inflight_until"]), (1, 30200))

    def test_partial_ack_preserves_new_arrivals_and_limits_queue(self):
        for table in ("pm_push", "pm_push_device"):
            for count in (0, 1, 20):
                with self.subTest(table=table, waiting=count):
                    conn = database()
                    add_account(conn, "acct-a")
                    fresh = [{"kind": "approval", "ticketId": f"new-{i}"} for i in range(count)]
                    a = {"kind": "approval", "ticketId": "A", "requestId": "a"}
                    initial = dict(inflight_id="claim", inflight_version="v",
                                   inflight_body=json.dumps({"items": [a], "heldOverflow": True, "heldUntil": 600}),
                                   items=json.dumps(fresh) if fresh else "[]")
                    if table == "pm_push":
                        add_legacy(conn, "sid", "desk-a", "https://push.example/l", 1000000, **initial)
                    else:
                        add_device(conn, "sid", "11111111-1111-4111-8111-111111111111", "acct-a", "desk-a", "https://push.example/d", 1000000, **initial)
                    sql = ack_items(table)
                    args = ("sid", "desk-a", "claim", 100, "v", 0, json.dumps([a]), 0, 0)
                    self.assertEqual(conn.execute(sql, (*args[:4], "stale", *args[5:])).fetchall(), [])
                    conn.execute("UPDATE " + table + " SET pause_until=200")
                    self.assertEqual(conn.execute(sql, args).fetchall(), [])
                    conn.execute("UPDATE " + table + " SET pause_until=0")
                    self.assertEqual(len(conn.execute(sql, args).fetchall()), 1)
                    self.assertEqual(conn.execute(sql, args).fetchall(), [])
                    row = conn.execute("SELECT * FROM " + table).fetchone()
                    self.assertIsNone(row["inflight_id"])
                    self.assertEqual(eval_json(row["items"]), (fresh + [a])[:20])
                    self.assertEqual(row["item_overflow"], int(count == 20))
                    self.assertEqual((row["paused_overflow"], row["pause_retry_at"]), (1, 600))
                    self.assertEqual((row["inflight_ready"], row["inflight_until"]),
                                     (1, 100) if count else (0, 60100))
                    if not count:
                        alarm = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET inflight_until=?+min("), table, "1" if table == "pm_push_device" else "0")
                        self.assertEqual(conn.execute(alarm, (60099, "desk-a", 60099, 60099, 60099)).fetchall(), [])
                        self.assertEqual(len(conn.execute(alarm, (60100, "desk-a", 60100, 60100, 60100)).fetchall()), 1)
                        self.assertEqual(conn.execute("SELECT inflight_ready FROM " + table).fetchone()[0], 1)
                    conn.close()

    def test_retiring_empty_retries_preserves_alerts_and_new_queue_work(self):
        for table in ("pm_push", "pm_push_device"):
            with self.subTest(table=table):
                conn = database()
                add_account(conn, "acct-a")
                for sid in ("empty", "notice", "overflow", "fresh"):
                    opts = dict(inflight_retry=1, inflight_ready=1, inflight_until=80)
                    if table == "pm_push":
                        add_legacy(conn, sid, "desk-a", "https://push.example/" + sid, 1000, **opts)
                    else:
                        add_device(conn, sid, sid, "acct-a", "desk-a", "https://push.example/" + sid, 1000, **opts)
                if table == "pm_push":
                    conn.execute("INSERT INTO notice_push_pending(session_digest,at_ms) VALUES('notice',75)")
                    alerts = sql_of(PUSH / "device.rs", "(EXISTS(SELECT 1 FROM model_quota_push q WHERE q.session_digest=pm_push.session_digest")
                else:
                    conn.execute("UPDATE pm_push_device SET notice_at=75 WHERE session_digest='notice'")
                    alerts = sql_of(PUSH / "device.rs", "(quota_pending=1 OR coalesce(notice_at>")
                conn.execute("UPDATE " + table + " SET item_overflow=1 WHERE session_digest='overflow'")
                conn.execute("UPDATE " + table + " SET test_pending=1 WHERE session_digest='fresh'")
                sql = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET inflight_retry=0,inflight_ready=0"),
                           table, alerts=fill(alerts, floor="?5"))
                self.assertEqual(conn.execute(sql, ("desk-a", 100, 100, 100, 50)).rowcount, 1)
                rows = conn.execute("SELECT session_digest,inflight_retry,inflight_ready FROM " + table).fetchall()
                self.assertEqual({tuple(row) for row in rows},
                                 {("empty",0,0),("notice",1,1),("overflow",1,1),("fresh",1,1)})
                conn.close()

    def test_legacy_ack_requeues_overflow_if_worker_reads_a_mixed_claim(self):
        conn = database()
        add_account(conn, "acct-a")
        add_legacy(conn, "sid", "desk-a", "https://push.example/l", 1000000,
                   inflight_id="claim", inflight_body='{"items":[{"kind":"approval"}],"overflow":true}', inflight_version="v")
        sql = ack_items("pm_push")
        args = ("sid", "desk-a", "claim", 100, "v", 0, "[]", 0, 1)
        self.assertEqual(len(conn.execute(sql, args).fetchall()), 1)
        row = conn.execute("SELECT item_overflow,inflight_ready,inflight_id FROM pm_push").fetchone()
        self.assertEqual(tuple(row), (1, 1, None))
        conn.execute("UPDATE pm_push SET inflight_id='overflow',inflight_version='v2',item_overflow=0,inflight_body=?",
                     ('{"items":[],"overflow":true}',))
        claimed = ("sid", "desk-a", "overflow", 200, "v2", 0, "[]", 0, 1)
        self.assertEqual(len(conn.execute(sql, claimed).fetchall()), 1)
        row = conn.execute("SELECT item_overflow,inflight_ready,inflight_id FROM pm_push").fetchone()
        self.assertEqual(tuple(row), (0, 0, None))

    def test_new_arrival_wakes_retry_but_not_active_display(self):
        for table in ("pm_push", "pm_push_device"):
            with self.subTest(table=table):
                conn = database()
                add_account(conn, "acct-a")
                args = dict(inflight_id="claim", inflight_body="body", inflight_version="v", inflight_ready=0, inflight_retry=0, revision=0)
                if table == "pm_push":
                    add_legacy(conn, "sid", "desk-a", "https://push.example/l", 1000000, **args)
                else:
                    add_device(conn, "sid", "11111111-1111-4111-8111-111111111111", "acct-a", "desk-a", "https://push.example/d", 1000000, **args)
                sql = fill(sql_of(PUSH / "notify.rs", "UPDATE {} SET event=?,urgent=?,urgent_until=?,revision=?"), table, "1" if table == "pm_push_device" else "0", waiting=waiting_items())
                def arrival(rev, name):
                    item = json.dumps([{"kind": "approval", "ticketId": name, "requestId": name}])
                    return conn.execute(sql, ("approval", "approval", 120000, rev, 30100, item, name, "desk-a", 100, rev, 100)).fetchall()
                queued = arrival(1, "B")
                self.assertEqual(len(queued), 1)
                self.assertIsNone(queued[0]["endpoint"])
                self.assertEqual(conn.execute("SELECT inflight_ready FROM " + table).fetchone()[0], 0)
                conn.execute("UPDATE " + table + " SET inflight_retry=1,inflight_id=NULL")
                ready = arrival(2, "C")
                self.assertEqual(len(ready), 1)
                self.assertTrue(ready[0]["endpoint"])
                self.assertEqual(conn.execute("SELECT inflight_ready FROM " + table).fetchone()[0], 1)
                conn.close()

    def test_busy_browser_gets_one_wake_after_ack_for_immediate_arrival(self):
        for table in ("pm_push", "pm_push_device"):
            for kind in ("approval", "accepted"):
                with self.subTest(table=table, kind=kind):
                    conn = database()
                    self.addCleanup(conn.close)
                    add_account(conn, "acct-a")
                    busy = dict(inflight_id="claim", inflight_version="v", inflight_body='{"items":[]}',
                                inflight_ready=0, inflight_until=30100, revision=1)
                    endpoint = "https://push.example/mobile"
                    trusted = "1" if table == "pm_push_device" else "0"
                    if table == "pm_push":
                        add_legacy(conn, "sid", "desk-a", endpoint, 1000000, **busy)
                    else:
                        add_device(conn, "sid", "11111111-1111-4111-8111-111111111111",
                                   "acct-a", "desk-a", endpoint, 1000000, **busy)
                    item = {"kind": kind, "ticketId": "B"}
                    if kind == "approval":
                        item.update(requestId="ask", instanceId="second")
                        sql = fill(sql_of(PUSH / "notify.rs", "UPDATE {} SET event=?,urgent=?,urgent_until=?,revision=?"),
                                   table, trusted, waiting=waiting_items())
                        args = (kind, kind, 120101, 2, 30101, json.dumps([item]), "B", "desk-a", 101, 2, 101)
                    else:
                        sql = fill(sql_of(PUSH / "notify.rs", "UPDATE {} SET event='accepted',revision=?"),
                                   table, trusted, waiting=waiting_items("?4"))
                        args = (2, 1, 30101, json.dumps([item]), "B", "desk-a", 101, 2, 101, 101)
                    queued = conn.execute(sql, args).fetchone()
                    self.assertIsNone(queued["endpoint"])
                    row = conn.execute("SELECT items,inflight_id,inflight_until FROM " + table).fetchone()
                    self.assertEqual((json.loads(row["items"]), row["inflight_id"], row["inflight_until"]),
                                     ([item], "claim", 30100))
                    retry = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET inflight_until=?+min("), table, trusted)
                    due = (105, "desk-a", 105, 105, 105)
                    self.assertEqual(conn.execute(retry, due).fetchall(), [])
                    ack = ("sid", "desk-a", "claim", 104, "v", 0, "[]", 0, 0)
                    self.assertIsNotNone(conn.execute(ack_items(table), ack).fetchone())
                    self.assertEqual([r["endpoint"] for r in conn.execute(retry, due)], [endpoint])
                    self.assertEqual(conn.execute(retry, due).fetchall(), [])
                    self.assertEqual(json.loads(conn.execute("SELECT items FROM " + table).fetchone()[0]), [item])

    def test_inflight_body_update_requires_current_version(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(conn, "computer", "11111111-1111-4111-8111-111111111111",
                   "acct-a", "desk-a", "https://push.example/computer", 1000,
                   inflight_id="claim", inflight_body="old-body", inflight_version="old-version")
        sql = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET inflight_body=?,inflight_version=?"), "pm_push_device", "1")
        same = ("old-body", "old-version", 300, 0, 0, "computer", "desk-a", 200, 200,
                "claim", "old-body", "old-version", 0, 0, 0, 1, 200)
        self.assertEqual(len(conn.execute(sql, same).fetchall()), 1)
        self.assertEqual(conn.execute("SELECT inflight_version FROM pm_push_device").fetchone()[0], "old-version")
        args = ("new-body", "new-version", 300, 0, 0, "computer", "desk-a", 200, 200,
                "claim", "old-body")
        self.assertEqual(conn.execute(sql, (*args, "wrong-version", 0, 0, 0, 1, 200)).fetchall(), [])
        self.assertEqual(len(conn.execute(sql, (*args, "old-version", 0, 0, 0, 1, 200)).fetchall()), 1)
        row = conn.execute("SELECT inflight_body,inflight_version FROM pm_push_device").fetchone()
        self.assertEqual((row["inflight_body"], row["inflight_version"]), ("new-body", "new-version"))
        self.assertEqual(conn.execute(sql, (*args, "old-version", 0, 0, 0, 1, 200)).fetchall(), [])

    def test_deferred_claim_requires_validated_snapshot(self):
        conn = database()
        add_account(conn, "acct-a")
        original = '{"urgent":"approval","items":[{"kind":"approval","ticketId":"a","requestId":"r"}]}'
        add_device(conn, "computer", "11111111-1111-4111-8111-111111111111",
                   "acct-a", "desk-a", "https://push.example/computer", 1000,
                   deferred=original, deferred_until=200)
        sql = digest_items("pm_push_device", "1", deferred=True)
        args = (30200, 120200, 200, 200, 200, 200, 200, 200, 200, 200, "desk-a", 200, "computer")
        self.assertEqual(conn.execute(sql, (*args, "stale snapshot")).fetchall(), [])
        self.assertEqual(conn.execute("SELECT deferred FROM pm_push_device").fetchone()[0], original)
        self.assertEqual(len(conn.execute(sql, (*args, original)).fetchall()), 1)
        self.assertEqual(conn.execute(sql, (*args, original)).fetchall(), [])

    def test_unclaimed_wake_retries_back_off_independent_of_transport_success(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(conn, "computer", "11111111-1111-4111-8111-111111111111",
                   "acct-a", "desk-a", "https://push.example/computer", 10**12,
                   inflight_ready=1, inflight_until=100, inflight_attempts=0)
        sql = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET inflight_until=?+min("), "pm_push_device", "1")
        def run(at):
            return conn.execute(sql, (at, "desk-a", at, at, at)).fetchall()
        self.assertEqual(len(run(100)), 1)
        row = conn.execute("SELECT inflight_attempts,inflight_until FROM pm_push_device").fetchone()
        self.assertEqual((row["inflight_attempts"], row["inflight_until"]), (1, 60100))
        self.assertEqual(run(100), [])
        # A successful network POST resets failure_count, not the no-ACK counter.
        conn.execute("UPDATE pm_push_device SET failure_count=0")
        self.assertEqual(len(run(60100)), 1)
        row = conn.execute("SELECT inflight_attempts,inflight_until FROM pm_push_device").fetchone()
        self.assertEqual((row["inflight_attempts"], row["inflight_until"]), (2, 180100))
        conn.execute("UPDATE pm_push_device SET inflight_attempts=7,inflight_until=200000,pause_until=300000")
        self.assertEqual(run(200000), [])
        self.assertEqual(len(run(300000)), 1)
        row = conn.execute("SELECT inflight_attempts,inflight_until FROM pm_push_device").fetchone()
        self.assertEqual((row["inflight_attempts"], row["inflight_until"]), (7, 3900000))

    def test_next_due_reads_both_tables(self):
        conn = database()
        # Match the pinned workerd limit when sqlite3 exposes it.
        if hasattr(conn, "setlimit"):
            conn.setlimit(sqlite3.SQLITE_LIMIT_COMPOUND_SELECT, 5)
            with self.assertRaisesRegex(sqlite3.OperationalError, "too many terms"):
                conn.execute(" UNION ALL ".join(["SELECT 1"] * 6))
        add_account(conn, "acct-a")
        add_legacy(conn, "sid", "desk-a", "https://push.example/a", 1000, due_at=700)
        add_device(
            conn, "sid-d", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/d", 1000,
            deferred_until=600,
        )
        add_device(
            conn, "sid-old", "22222222-2222-4222-8222-222222222222",
            "acct-a", "desk-a", "https://push.example/old", 50, due_at=10,
        )
        sql = sql_of(PUSH / "digest.rs", "SELECT min(due) AS due FROM (")
        self.assertEqual(conn.execute(sql, ("desk-a", 100)).fetchone()["due"], 600)
        conn.execute("UPDATE pm_push SET paused_notice_at=60,pause_until=400")
        self.assertEqual(conn.execute(sql, ("desk-a", 100)).fetchone()["due"], 400)
        conn.execute("UPDATE pm_push SET paused_notice_at=NULL,pause_until=0,paused_items='[{}]',pause_retry_at=300")
        self.assertEqual(conn.execute(sql, ("desk-a", 100)).fetchone()["due"], 300)
        conn.execute("UPDATE pm_push SET paused_items='[]',inflight_retry=1,inflight_until=200")
        self.assertEqual(conn.execute(sql, ("desk-a", 100)).fetchone()["due"], 200)
        conn.execute("UPDATE pm_push SET inflight_retry=0,inflight_until=0")
        conn.execute("UPDATE pm_push_device SET deferred_until=NULL WHERE session_digest='sid-d'")
        self.assertEqual(conn.execute(sql, ("desk-a", 100)).fetchone()["due"], 700)
        conn.execute("UPDATE pm_push SET due_at=NULL")
        self.assertIsNone(conn.execute(sql, ("desk-a", 100)).fetchone()["due"])
        conn.execute("INSERT INTO pm_push_digest_transport(id,trusted,session_digest,desk,endpoint,scope,remaining,due_at,state,next_at,updated_at) VALUES('batch',1,'sid-d','desk-a','https://push.example/d','{}','{}',120,'queued',250,120)")
        self.assertEqual(conn.execute(sql, ("desk-a", 100)).fetchone()["due"], 250)
        conn.execute("UPDATE pm_push_device SET pause_until=300 WHERE session_digest='sid-d'")
        self.assertEqual(conn.execute(sql, ("desk-a", 100)).fetchone()["due"], 300)
        conn.execute("UPDATE pm_push_digest_transport SET state='unknown'")
        self.assertIsNone(conn.execute(sql, ("desk-a", 100)).fetchone()["due"])

    def test_preference_hold_and_combine(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", 1000,
            due_at=1000, combine=0,
        )
        later = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET hold_until=?"), "pm_push_device")
        # 已有更晚的 due_at 时保持原截止时间。
        changed = conn.execute(later, (500, 500, "sid", "desk-a", 100)).rowcount
        self.assertEqual(changed, 1)
        row = conn.execute("SELECT hold_until,due_at FROM pm_push_device").fetchone()
        self.assertEqual((row["hold_until"], row["due_at"]), (500, 1000))
        # 原 due_at 更早时推迟到 until。
        conn.execute("UPDATE pm_push_device SET due_at=300,hold_until=0")
        conn.execute(later, (500, 500, "sid", "desk-a", 100))
        row = conn.execute("SELECT hold_until,due_at FROM pm_push_device").fetchone()
        self.assertEqual((row["hold_until"], row["due_at"]), (500, 500))
        # 没有排队中的交付时只记 hold_until，不凭空设置 due_at。
        conn.execute("UPDATE pm_push_device SET due_at=NULL,hold_until=0")
        conn.execute(later, (500, 500, "sid", "desk-a", 100))
        row = conn.execute("SELECT hold_until,due_at FROM pm_push_device").fetchone()
        self.assertEqual((row["hold_until"], row["due_at"]), (500, None))

        other = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET combine=?, hold_until=0"), "pm_push_device")
        changed = conn.execute(other, (1, "sid", "desk-a", 100)).rowcount
        self.assertEqual(changed, 1)
        row = conn.execute("SELECT combine,hold_until FROM pm_push_device").fetchone()
        self.assertEqual((row["combine"], row["hold_until"]), (1, 0))
        # 过期设备、错误 desk 不更新。
        self.assertEqual(conn.execute(other, (0, "sid", "desk-a", 1000)).rowcount, 0)
        self.assertEqual(conn.execute(other, (0, "sid", "desk-b", 100)).rowcount, 0)


class PushNotifySqlTest(unittest.TestCase):
    def test_paused_producer_keeps_recent_items_and_flags_overflow(self):
        for table in ("pm_push", "pm_push_device"):
            with self.subTest(table=table):
                conn = database()
                conn.execute("PRAGMA reverse_unordered_selects=ON")
                add_account(conn, "acct-a")
                if table == "pm_push":
                    add_legacy(conn, "sid", "desk-a", "https://push.example/l", 1000000, pause_until=900)
                else:
                    add_device(conn, "sid", "device", "acct-a", "desk-a", "https://push.example/d", 1000000, pause_until=900)
                source = PUSH / "notify.rs"
                candidates = sql_of(source, "SELECT value,0 AS age,-CAST(key AS INTEGER) AS position FROM json_each(?1)")
                waiting = bounded_items(candidates, "paused_overflow", "paused_items", "paused_overflow")
                sql = fill(sql_of(source, "UPDATE {} SET {waiting}"), table, waiting=waiting)
                items = [{"kind": "approval", "ticketId": f"item-{i}"} for i in range(21)]
                args = (json.dumps(items), 100, "{}", "desk-a", 100, 100, 2)
                self.assertEqual(conn.execute(sql, args).rowcount, 1)
                row = conn.execute("SELECT paused_items,paused_overflow FROM " + table).fetchone()
                self.assertEqual(eval_json(row["paused_items"]), items[:0:-1])
                self.assertEqual(row["paused_overflow"], 1)
                conn.close()

    def test_immediate_queue_keeps_latest_in_arrival_order_for_both_subscriptions(self):
        for table in ("pm_push", "pm_push_device"):
            for letters in ("ABCDEFGHIJKLMNOPQRSTU", "UTSRQPONMLKJIHGFEDCBA", "ZPOMNLKJIHGFEDCBATRQS"):
                with self.subTest(table=table, letters=letters):
                    conn = database()
                    conn.execute("PRAGMA reverse_unordered_selects=ON")
                    add_account(conn, "acct-a")
                    if table == "pm_push":
                        add_legacy(conn, "sid", "desk-a", "https://push.example/l", 1000000, revision=0)
                    else:
                        add_device(conn, "sid", "11111111-1111-4111-8111-111111111111", "acct-a", "desk-a", "https://push.example/d", 1000000, revision=0)
                    sql = fill(sql_of(PUSH / "notify.rs", "UPDATE {} SET event=?,urgent=?,urgent_until=?,revision=?"), table, "1" if table == "pm_push_device" else "0", waiting=waiting_items())
                    for rev, letter in enumerate(letters, 1):
                        item = json.dumps([{"kind": "approval", "ticketId": "ticket-" + letter, "requestId": "ask-" + letter}])
                        self.assertEqual(len(conn.execute(sql, ("approval", "approval", 120000, rev, 30100, item, "ticket-" + letter, "desk-a", 100, rev, 100)).fetchall()), 1)
                        self.assertEqual(conn.execute("SELECT item_overflow FROM " + table).fetchone()[0], int(rev > 20))
                    items = eval_json(conn.execute("SELECT items FROM " + table).fetchone()[0])
                    self.assertEqual([item["requestId"][-1] for item in items], list(reversed(letters[-20:])))
                    conn.close()

    def test_single_batch_overflow_keeps_last_twenty(self):
        letters = "ABCDEFGHIJKLMNOPQRSTU"
        for table in ("pm_push", "pm_push_device"):
            with self.subTest(table=table):
                conn = database()
                add_account(conn, "acct-a")
                if table == "pm_push":
                    add_legacy(conn, "sid", "desk-a", "https://push.example/l", 1000000, revision=0)
                else:
                    add_device(conn, "sid", "11111111-1111-4111-8111-111111111111", "acct-a", "desk-a", "https://push.example/d", 1000000, revision=0)
                sql = fill(sql_of(PUSH / "notify.rs", "UPDATE {} SET event=?,urgent=?,urgent_until=?,revision=?"), table, "1" if table == "pm_push_device" else "0", waiting=waiting_items())
                items = json.dumps([{"kind": "approval", "ticketId": "ticket-" + letter, "requestId": "ask-" + letter} for letter in letters])
                self.assertEqual(len(conn.execute(sql, ("approval", "approval", 120000, 1, 30100, items, "ticket-U", "desk-a", 100, 1, 100)).fetchall()), 1)
                queued = eval_json(conn.execute("SELECT items FROM " + table).fetchone()[0])
                self.assertEqual([item["requestId"][-1] for item in queued], list(reversed(letters[-20:])))
                conn.close()

    def test_defer_urgent_merges_and_prefers_approval(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", 1000,
            revision=0, delivered_count=3, items='[{"kind":"accepted","ticketId":"old"}]',
        )
        sql = fill(sql_of(PUSH / "notify.rs", "UPDATE {} SET\n            deferred=CASE"), "pm_push_device", waiting=waiting_items("?15"))
        def params(event, items, until, at, revision):
            return (
                at, event, event, items, '{"urgent":"' + event + '","items":' + items + '}',
                at, until, until, event, at, event, event, at, event, items, revision,
                "desk-a", at, revision,
            )
        review_items = '[{"kind":"review","ticketId":"task-1"}]'
        changed = conn.execute(sql, params("review", review_items, 2000, 100, 1)).rowcount
        self.assertEqual(changed, 1)
        row = conn.execute("SELECT * FROM pm_push_device").fetchone()
        deferred = eval_json(row["deferred"])
        self.assertEqual(deferred["urgent"], "review")
        self.assertEqual([i["ticketId"] for i in deferred["items"]], ["task-1"])
        self.assertEqual(row["deferred_until"], 2000)
        self.assertEqual((row["event"], row["urgent"], row["urgent_until"]), ("review", "review", 0))
        self.assertEqual(row["revision"], 1)
        self.assertEqual(row["delivered_count"], 0)
        # 还没被浏览器取走的旧事项留着，不被这次覆盖。
        self.assertEqual([i["ticketId"] for i in eval_json(row["items"])], ["task-1", "old"])

        approval_items = '[{"kind":"approval","ticketId":"task-2","requestId":"req-2"}]'
        conn.execute(sql, params("approval", approval_items, 3000, 200, 2))
        row = conn.execute("SELECT * FROM pm_push_device").fetchone()
        deferred = eval_json(row["deferred"])
        self.assertEqual(deferred["urgent"], "approval")
        self.assertEqual(sorted(i["ticketId"] for i in deferred["items"]), ["task-1", "task-2"])
        self.assertEqual(row["deferred_until"], 3000)
        self.assertEqual((row["event"], row["urgent"]), ("approval", "approval"))

        # 后续普通 review 不覆盖已有的加急审批，重复项去重，截止时间取更晚的。
        conn.execute(sql, params("review", review_items, 1500, 300, 3))
        row = conn.execute("SELECT * FROM pm_push_device").fetchone()
        deferred = eval_json(row["deferred"])
        self.assertEqual(deferred["urgent"], "approval")
        self.assertEqual(sorted(i["ticketId"] for i in deferred["items"]), ["task-1", "task-2"])
        self.assertEqual(row["deferred_until"], 3000)
        self.assertEqual((row["event"], row["urgent"]), ("approval", "approval"))

        # 同一 revision 不重复处理。
        self.assertEqual(conn.execute(sql, params("review", review_items, 1500, 300, 3)).rowcount, 0)
        # 过期设备不更新。
        self.assertEqual(conn.execute(sql, params("review", review_items, 1500, 2000, 4)).rowcount, 0)

    def test_immediate_urgent_and_accepted_returning(self):
        conn = database()
        add_account(conn, "acct-a")
        add_legacy(conn, "sid-l", "desk-a", "https://push.example/l", 1000, revision=0)
        add_device(
            conn, "sid-d", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/d", 1000, revision=0,
        )
        urgent = fill(sql_of(PUSH / "notify.rs", "UPDATE {} SET event=?,urgent=?,urgent_until=?,revision=?"), "pm_push_device", "1", waiting=waiting_items())
        items = '[{"kind":"approval","ticketId":"task-1","requestId":"req-1"}]'
        rows = conn.execute(
            urgent, ("approval", "approval", 120100, 1, 30100, items, "task-1", "desk-a", 100, 1, 100)
        ).fetchall()
        self.assertEqual(len(rows), 1)
        self.assertEqual((rows[0]["endpoint"], rows[0]["session_digest"], rows[0]["trusted"]),
                         ("https://push.example/d", "sid-d", 1))
        row = conn.execute("SELECT * FROM pm_push_device").fetchone()
        self.assertEqual(row["revision"], 1)
        self.assertEqual(row["delivered_count"], 0)
        self.assertEqual(row["ticket_hint"], "task-1")
        self.assertEqual(eval_json(row["items"]), eval_json(items))
        # 同一 revision 不会重复投递。
        self.assertEqual(conn.execute(
            urgent, ("approval", "approval", 120100, 1, 30100, items, "task-1", "desk-a", 100, 1, 100)
        ).fetchall(), [])

        accepted = fill(sql_of(PUSH / "notify.rs", "UPDATE {} SET event='accepted',revision=?"), "pm_push_device", "1", waiting=waiting_items("?4"))
        conn.execute("UPDATE pm_push_device SET revision=1,combine=1,hold_until=0")
        self.assertEqual(conn.execute(
            accepted, (2, 1, 30100, '[{"kind":"accepted","ticketId":"task-2"}]', "task-2", "desk-a", 100, 2, 100, 100)
        ).fetchall(), [])
        conn.execute("UPDATE pm_push_device SET combine=0,hold_until=500")
        self.assertEqual(conn.execute(
            accepted, (2, 1, 30100, '[{"kind":"accepted","ticketId":"task-2"}]', "task-2", "desk-a", 100, 2, 100, 100)
        ).fetchall(), [])
        conn.execute("UPDATE pm_push_device SET hold_until=0")
        rows = conn.execute(
            accepted, (2, 1, 30100, '[{"kind":"accepted","ticketId":"task-2"}]', "task-2", "desk-a", 100, 2, 100, 100)
        ).fetchall()
        self.assertEqual(len(rows), 1)
        row = conn.execute("SELECT * FROM pm_push_device").fetchone()
        self.assertEqual((row["event"], row["revision"], row["delivered_count"], row["ticket_hint"]),
                         ("accepted", 2, 1, "task-2"))


    def test_items_wait_until_the_browser_takes_them(self):
        """连着两次通知，浏览器只来取一次：两件都要在；处理完的不再提醒。"""
        conn = database()
        add_account(conn, "acct-a")
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/d", 10**12, revision=0,
        )
        urgent = fill(sql_of(PUSH / "notify.rs", "UPDATE {} SET event=?,urgent=?,urgent_until=?,revision=?"),
                      "pm_push_device", "1", waiting=waiting_items())
        accepted = fill(sql_of(PUSH / "notify.rs", "UPDATE {} SET event='accepted',revision=?"),
                        "pm_push_device", "1", waiting=waiting_items("?4"))
        def ask(n):
            return '[{"kind":"approval","requestId":"r%d","ticketId":"t%d"}]' % (n, n)
        conn.execute(urgent, ("approval", "approval", 9, 1, 30100, ask(1), "t1", "desk-a", 100, 1, 100)).fetchall()
        conn.execute(urgent, ("approval", "approval", 9, 2, 30100, ask(2), "t2", "desk-a", 100, 2, 100)).fetchall()
        conn.execute(accepted, (3, 1, 30100, '[{"kind":"accepted","ticketId":"t3"}]', "t3", "desk-a", 100, 3, 100, 100)).fetchall()
        def waits():
            return [i["ticketId"] for i in eval_json(
                conn.execute("SELECT items FROM pm_push_device").fetchone()["items"])]
        self.assertEqual(sorted(waits()), ["t1", "t2", "t3"])

        # 在电脑上批掉 t1 后，手机醒来不再说它要审批。
        done = fill(sql_of(PUSH / "items.rs", "UPDATE {} SET resolved=CASE"), "pm_push_device", keep=item_key())
        patch = '{"approval:t1:r1":{"kind":"approval","ticketId":"t1","requestId":"r1"}}'
        conn.execute(done, (0, patch, patch, 200, patch, "desk-a", 200))
        self.assertEqual(sorted(waits()), ["t2", "t3"])

        # 一直没人来取也不会越攒越多，留最新的 20 件。
        for n in range(4, 40):
            conn.execute(urgent, ("approval", "approval", 9, n, 30100, ask(n), "t", "desk-a", 100, n, 100)).fetchall()
        self.assertEqual(len(waits()), 20)
        self.assertEqual(waits()[0], "t39")

    def test_a_review_that_comes_back_is_no_longer_resolved(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/d", 10**12,
            resolved='{"review:t1":{"kind":"review","ticketId":"t1"},"review:t2":{"kind":"review","ticketId":"t2"}}',
            resolved_at=100,
        )
        sql = fill(sql_of(PUSH / "items.rs", "UPDATE {} SET resolved=(SELECT"), "pm_push_device", key=item_key())
        conn.execute(sql, ('[{"kind":"review","ticketId":"t1"}]', "desk-a"))
        row = conn.execute("SELECT resolved FROM pm_push_device").fetchone()
        self.assertEqual(eval_json(row["resolved"]), {"review:t2": {"kind": "review", "ticketId": "t2"}})
        conn.execute(sql, ('[{"kind":"review","ticketId":"t2"}]', "desk-a"))
        self.assertEqual(conn.execute("SELECT resolved FROM pm_push_device").fetchone()["resolved"], "{}")


class PushDeviceAlertsTest(unittest.TestCase):
    """额度和公告提醒也要送到常用设备，登录过期后照样送。"""

    def setUp(self):
        self.conn = conn = database()
        add_account(conn, "acct-a")
        add_account(conn, "acct-b")
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/d", 10**12,
        )
        add_device(
            conn, "sid-b", "22222222-2222-4222-8222-222222222222",
            "acct-b", "desk-b", "https://push.example/b", 10**12,
        )

    def row(self):
        return self.conn.execute(
            "SELECT quota_opted_at,quota_pending,notice_at FROM pm_push_device WHERE session_digest='sid'"
        ).fetchone()

    def test_quota_wake_reaches_a_device_that_opted_in(self):
        conn = self.conn
        wake = sql_of(SERVICE / "push.rs", "UPDATE pm_push_device SET quota_pending=1")
        opt = sql_of(SERVICE / "push.rs", "UPDATE pm_push_device SET quota_opted_at=?")
        params = (500, "desk-a", "acct-a", 500)
        self.assertEqual(conn.execute(wake, params).fetchall(), [])
        conn.execute(opt, (400, "sid"))
        rows = conn.execute(wake, params).fetchall()
        self.assertEqual([(r["session_digest"], r["trusted"]) for r in rows], [("sid", 1)])
        self.assertEqual(self.row()["quota_pending"], 1)
        # 还没取走时不重复叫醒；别的账号不受影响。
        self.assertEqual(conn.execute(wake, params).fetchall(), [])
        self.assertEqual(conn.execute(
            "SELECT quota_pending FROM pm_push_device WHERE session_digest='sid-b'").fetchone()[0], 0)
        # 开启之前发生的超额不补发。
        conn.execute("UPDATE pm_push_device SET quota_pending=0,quota_opted_at=600")
        self.assertEqual(conn.execute(wake, params).fetchall(), [])

    def test_notice_wake_reaches_both_kinds_of_browser(self):
        conn = self.conn
        add_legacy(conn, "login", "desk-a", "https://push.example/l", 10**12)
        find = sql_of(SERVICE / "push.rs", "SELECT p.session_digest,p.endpoint,0 AS trusted")
        rows = conn.execute(find, ("acct-a", 500)).fetchall()
        self.assertEqual(sorted((r["session_digest"], r["trusted"]) for r in rows), [("login", 0), ("sid", 1)])
        mark = sql_of(SERVICE / "push.rs", "UPDATE pm_push_device SET notice_at=max")
        allowed = '[{"trusted":1,"sid":"sid","endpoint":"https://push.example/d"}]'
        conn.execute(mark, (500, 500, "acct-a", allowed))
        conn.execute(mark, (400, 500, "acct-a", allowed))
        # A failed send does not discard the durable pending notice.
        self.assertEqual(self.row()["notice_at"], 500)

        # A wake peeks without consuming; ACK is the only operation that
        # clears this alert and is covered by the lease SQL tests.
        peek = sql_of(PUSH / "device.rs", "SELECT CASE WHEN notice_at>?2")
        snapshot = conn.execute(peek, ("sid", 100)).fetchone()
        self.assertEqual((snapshot["notice"], snapshot["quota"]), (1, 0))
        self.assertEqual(self.row()["notice_at"], 500)

    def test_rejected_legacy_trust_keeps_quota_choice(self):
        conn = self.conn
        add_legacy(conn, "login", "desk-a", "https://push.example/l", 10**12)
        conn.execute("INSERT INTO model_quota_push(session_digest,opted_at,pending) VALUES('login',300,1)")
        insert = sql_of(PUSH / "device.rs", "INSERT INTO pm_push_device")
        args = ("new-token", "new-device", "acct-a", "desk-a", "手机", "ios", "https://push.example/l", 100, 1000, "login")
        self.assertEqual(conn.execute(insert, args).fetchall(), [])
        row = conn.execute("SELECT opted_at,pending FROM model_quota_push WHERE session_digest='login'").fetchone()
        self.assertEqual(tuple(row), (300, 1))


class PushRouteSqlTest(unittest.TestCase):
    def test_status_test_pending_and_items_ack(self):
        conn = database()
        add_account(conn, "acct-a")
        items = '[{"kind":"approval","ticketId":"task-1","requestId":"req-1"}]'
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", 1000,
            items=items, test_pending=1, last_delivered_at=800, failure_count=0,
        )
        status = fill(sql_of(PUSH / "route.rs", "SELECT event,revision,combine"), "pm_push_device")
        row = conn.execute(status, ("sid", "desk-a", 100)).fetchone()
        self.assertEqual(row["test_pending"], 1)
        self.assertEqual(row["items"], items)
        self.assertEqual(row["last_delivered_at"], 800)
        self.assertIsNone(conn.execute(status, ("sid", "desk-a", 1000)).fetchone())

        # A pause prevents the atomic snapshot claim from consuming either item
        # or test flag; the claim stays recoverable until an ACK.
        claim = fill(sql_of(PUSH / "route.rs", "UPDATE {} SET items='[]',event=NULL,test_pending=0"), "pm_push_device")
        args = ("claim", "{}", "version", 30100, 0, "sid", "desk-a", 100, 100, 0, items, None,
                1, "{}", 0, 0, 0, 0, None, 0, None, "{}", 0, 0, 0, 0)
        conn.execute("UPDATE pm_push_device SET pause_until=500 WHERE session_digest='sid'")
        self.assertEqual(conn.execute(claim, args).rowcount, 0)
        conn.execute("UPDATE pm_push_device SET pause_until=0 WHERE session_digest='sid'")
        self.assertEqual(conn.execute(claim, args).rowcount, 1)
        row = conn.execute("SELECT items,test_pending,inflight_id,inflight_body FROM pm_push_device").fetchone()
        self.assertEqual(tuple(row), ("[]", 0, "claim", "{}"))

    def test_wake_claim_has_one_winner_and_retries_changed_snapshot(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(conn, "sid", "device", "acct-a", "desk-a", "https://push.example/a", 1000,
                   revision=1, event="accepted", items='[{"kind":"accepted","ticketId":"B"}]')
        claim = fill(sql_of(PUSH / "route.rs", "UPDATE {} SET items='[]',event=NULL,test_pending=0"), "pm_push_device")
        def args(row):
            return ("lease-id", "{}", "version", 30100, 0, "sid", "desk-a", 100, 100,
                    row["revision"], row["items"], row["event"], row["test_pending"],
                    row["pause_summary"], row["pause_legacy_summary"], row["notice_generation"], row["quota_generation"],
                    row["delivered_count"], row["urgent"], row["urgent_until"], row["ticket_hint"],
                    row["resolved"], row["resolved_at"], row["item_overflow"], row["inflight_retry"], row["inflight_ready"])
        before = conn.execute("SELECT * FROM pm_push_device").fetchone()
        merged = '[{"kind":"accepted","ticketId":"A"},{"kind":"accepted","ticketId":"B"}]'
        conn.execute("UPDATE pm_push_device SET items=? WHERE session_digest='sid'", (merged,))
        self.assertEqual(conn.execute(claim, args(before)).rowcount, 0)
        current = conn.execute("SELECT * FROM pm_push_device").fetchone()
        self.assertEqual(conn.execute(claim, args(current)).rowcount, 1)
        self.assertEqual(conn.execute(claim, args(current)).rowcount, 0)
        row = conn.execute("SELECT items,event,inflight_id FROM pm_push_device").fetchone()
        self.assertEqual(tuple(row), ("[]", None, "lease-id"))
        self.assertEqual({v["ticketId"] for v in eval_json(current["items"])}, {"A", "B"})

    def test_endpoint_owner_change_is_rejected_without_touching_old_state(self):
        conn = database()
        add_account(conn, "acct-a")
        add_account(conn, "acct-b")
        add_session(conn, "old", "acct-a", 1000)
        add_session(conn, "new", "acct-b", 1000)
        endpoint = "https://push.example/owned"
        add_legacy(conn, "old", "desk-a", endpoint, 1000,
                   pause_until=900, paused_items='[{"kind":"approval","ticketId":"task"}]',
                   paused_pending='{"digest":"task"}', pause_summary='{"digest":"task"}',
                   paused_notice_at=50, paused_quota=1, pause_due='{"digest":"task"}',
                   inflight_id="old-claim", inflight_body='{"items":[]}', inflight_until=800,
                   inflight_ready=1, inflight_attempts=4, notice_generation=7, quota_generation=9)
        subscribe = sql_of(PUSH / "route.rs", "INSERT INTO pm_push(session_digest,desk,endpoint,expires_at)")
        # Re-registering from the same session keeps the current pause.
        conn.execute(subscribe, ("old", "desk-a", endpoint, 1000, 100))
        self.assertEqual(conn.execute("SELECT pause_until FROM pm_push").fetchone()[0], 900)
        # A different owner cannot take this endpoint or inherit its state.
        changed = conn.execute(subscribe, ("new", "desk-b", endpoint, 1000, 100)).rowcount
        self.assertEqual(changed, 0)
        row = conn.execute("SELECT * FROM pm_push").fetchone()
        self.assertEqual((row["session_digest"], row["desk"], row["pause_until"],
                          row["inflight_id"], row["notice_generation"]),
                         ("old", "desk-a", 900, "old-claim", 7))

    def test_trusted_endpoint_update_does_not_delete_another_subscription(self):
        conn = database()
        add_account(conn, "acct-a")
        add_account(conn, "acct-b")
        add_device(conn, "one", "id-one", "acct-a", "desk-a", "https://push.example/one", 1000,
                   pause_until=900)
        add_legacy(conn, "other", "desk-b", "https://push.example/two", 1000, account_id="acct-b")
        update = sql_of(PUSH / "route.rs", "UPDATE pm_push_device SET endpoint=?1,last_used_at=?2")
        self.assertEqual(conn.execute(update, ("https://push.example/two", 100, 1000, "one", "desk-a")).rowcount, 0)
        self.assertEqual(conn.execute("SELECT endpoint,pause_until FROM pm_push_device WHERE session_digest='one'").fetchone()[:],
                         ("https://push.example/one", 900))
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push WHERE session_digest='other'").fetchone()[0], 1)
        self.assertEqual(conn.execute(update, ("https://push.example/new", 100, 1000, "one", "desk-a")).rowcount, 1)
        self.assertEqual(conn.execute("SELECT pause_until FROM pm_push_device WHERE session_digest='one'").fetchone()[0], 900)

    def test_test_endpoint_lookup_and_test_pending(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", 1000,
        )
        lookup = fill(sql_of(PUSH / "route.rs", "SELECT endpoint FROM {}"), "pm_push_device")
        self.assertEqual(conn.execute(lookup, ("sid", "desk-a", 100)).fetchone()["endpoint"],
                         "https://push.example/device")
        self.assertIsNone(conn.execute(lookup, ("sid", "desk-b", 100)).fetchone())
        mark = fill(sql_of(PUSH / "route.rs", "UPDATE {} SET test_pending=1"), "pm_push_device")
        self.assertEqual(conn.execute(mark, ("sid", "desk-a", 100, 100)).rowcount, 1)
        self.assertEqual(conn.execute("SELECT test_pending FROM pm_push_device").fetchone()[0], 1)

    def test_browser_selection_uses_own_push_cookie_only(self):
        conn = database()
        add_account(conn, "acct-a")
        add_account(conn, "acct-b")
        add_device(
            conn, "push-sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", 1000,
        )
        select = sql_of(
            PUSH / "device.rs",
            "SELECT id,desk FROM pm_push_device\n            WHERE session_digest=? AND account_id=? AND desk=? AND expires_at>?",
        )
        row = conn.execute(select, ("push-sid", "acct-a", "desk-a", 100)).fetchone()
        self.assertEqual(row["id"], "11111111-1111-4111-8111-111111111111")
        # 另一个账号的浏览器会话不能借用这个 push cookie。
        self.assertIsNone(conn.execute(select, ("push-sid", "acct-b", "desk-a", 100)).fetchone())
        self.assertIsNone(conn.execute(select, ("push-sid", "acct-a", "desk-b", 100)).fetchone())
        self.assertIsNone(conn.execute(select, ("push-sid", "acct-a", "desk-a", 1000)).fetchone())

    def test_touch_extends_trust_expiry(self):
        conn = database()
        add_account(conn, "acct-a")
        add_device(
            conn, "sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", 500,
        )
        touch = sql_of(PUSH / "device.rs", "UPDATE pm_push_device SET last_used_at=?,expires_at=max")
        ttl = 90 * 24 * 60 * 60 * 1000
        self.assertEqual(conn.execute(touch, (100, 100 + ttl, "sid", 100)).rowcount, 1)
        row = conn.execute("SELECT last_used_at,expires_at FROM pm_push_device").fetchone()
        self.assertEqual((row["last_used_at"], row["expires_at"]), (100, 100 + ttl))
        # 不会缩短已有的更长有效期。
        conn.execute("UPDATE pm_push_device SET expires_at=?", (100 + ttl * 2,))
        conn.execute(touch, (200, 200 + ttl, "sid", 200))
        self.assertEqual(conn.execute("SELECT expires_at FROM pm_push_device").fetchone()[0], 100 + ttl * 2)
        # 过期设备不续期。
        conn.execute("UPDATE pm_push_device SET expires_at=50")
        self.assertEqual(conn.execute(touch, (200, 200 + ttl, "sid", 200)).rowcount, 0)


class PushDeliverySqlTest(unittest.TestCase):
    def test_success_failure_alert_and_gone_cleanup(self):
        conn = database()
        add_account(conn, "acct-a")
        add_session(conn, "legacy-sid", "acct-a", 1000)
        add_legacy(conn, "legacy-sid", "desk-a", "https://push.example/legacy", 1000)
        add_device(
            conn, "device-sid", "11111111-1111-4111-8111-111111111111",
            "acct-a", "desk-a", "https://push.example/device", 1000,
            failure_count=2,
        )
        source = (PUSH / "deliver.rs").read_text()

        def const(name):
            match = re.search(r'const ' + name + r': &str =\s*"(.*?)";', source, re.S)
            assert match, name
            return match.group(1)

        success = const("SUCCESS_DEVICE")
        failure = const("FAILURE_DEVICE")
        alert = const("ALERT_DEVICE")
        delete = const("DELETE_DEVICE")

        # 成功送达记录最近送达时间并清零连续失败。
        conn.execute(success, (900, "device-sid", "https://push.example/device"))
        row = conn.execute("SELECT last_delivered_at,failure_count FROM pm_push_device").fetchone()
        self.assertEqual((row["last_delivered_at"], row["failure_count"]), (900, 0))

        # 连续失败到第 3 次时写一条其他渠道可读的安全事件，之后不重复写。
        for attempt, at in enumerate((1000, 1100, 1200, 1300), start=1):
            conn.execute(failure, (at, "device-sid", "https://push.example/device"))
            conn.execute(alert, (at, "device-sid", "https://push.example/device"))
            count = conn.execute("SELECT failure_count,last_failure_at FROM pm_push_device").fetchone()
            self.assertEqual(count["failure_count"], attempt)
            self.assertEqual(count["last_failure_at"], at)
        events = conn.execute("SELECT kind,object_id,at_ms FROM account_security_events WHERE kind='push_failing'").fetchall()
        self.assertEqual([(e["kind"], e["object_id"], e["at_ms"]) for e in events],
                         [("push_failing", "11111111-1111-4111-8111-111111111111", 1200)])

        # 404/410 直接删除订阅，之后不再成为投递目标。
        conn.execute(delete, ("device-sid", "https://push.example/device"))
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push_device").fetchone()[0], 0)
        # 已删除设备的告警不会再插入事件。
        conn.execute(alert, (1400, "device-sid", "https://push.example/device"))
        self.assertEqual(conn.execute("SELECT count(*) FROM account_security_events WHERE kind='push_failing'").fetchone()[0], 1)

        # 旧登录订阅失败告警通过 browser_sessions 找到账号；会话删掉后找不到就不写。
        legacy_failure = const("FAILURE_LEGACY")
        legacy_alert = const("ALERT_LEGACY")
        legacy_delete = const("DELETE_LEGACY")
        conn.execute("UPDATE pm_push SET failure_count=2 WHERE session_digest='legacy-sid'")
        conn.execute(legacy_failure, (1500, "legacy-sid", "https://push.example/legacy"))
        conn.execute(legacy_alert, (1500, "legacy-sid", "https://push.example/legacy"))
        events = conn.execute("SELECT kind,object_id,at_ms FROM account_security_events WHERE kind='push_failing' ORDER BY id").fetchall()
        self.assertEqual([(e["kind"], e["object_id"], e["at_ms"]) for e in events],
                         [("push_failing", "11111111-1111-4111-8111-111111111111", 1200),
                          ("push_failing", "browser", 1500)])
        conn.execute("DELETE FROM browser_sessions WHERE digest='legacy-sid'")
        # 级联已经删掉旧订阅，再执行告警 SQL 也不会插入事件。
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push").fetchone()[0], 0)
        conn.execute(legacy_alert, (1600, "legacy-sid", "https://push.example/legacy"))
        self.assertEqual(conn.execute("SELECT count(*) FROM account_security_events WHERE kind='push_failing'").fetchone()[0], 2)
        conn.execute(legacy_delete, ("legacy-sid", "https://push.example/legacy"))
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push").fetchone()[0], 0)


class PushPreferenceSqlTest(unittest.TestCase):
    def test_preference_upsert_and_read(self):
        conn = database()
        add_account(conn, "acct-a")
        save = sql_of(PUSH / "filter.rs", "INSERT INTO pm_push_preference")
        load = sql_of(PUSH / "filter.rs", "SELECT approval,accepted,review,projects")
        first = (
            "desk-a", "acct-a", 0, 1, 1, '["p1","p2"]', 1320, 420, 480, 0, 10,
        )
        conn.execute(save, first)
        row = conn.execute(load, ("desk-a",)).fetchone()
        self.assertEqual(
            tuple(row), (0, 1, 1, '["p1","p2"]', 1320, 420, 480, 0)
        )
        # 再次保存覆盖同一行，不是插入新行；关闭免打扰时清空时段。
        second = (
            "desk-a", "acct-a", 1, 0, 1, '[]', None, None, 0, 1, 20,
        )
        conn.execute(save, second)
        self.assertEqual(conn.execute("SELECT count(*) FROM pm_push_preference").fetchone()[0], 1)
        row = conn.execute(load, ("desk-a",)).fetchone()
        self.assertEqual(
            tuple(row), (1, 0, 1, "[]", None, None, 0, 1)
        )
        self.assertIsNone(conn.execute(load, ("desk-missing",)).fetchone())


class DigestTransportSqlTest(unittest.TestCase):
    def setUp(self):
        self.db = database()
        add_account(self.db, "acct-a")
        add_device(self.db, "sid", "11111111-1111-4111-8111-111111111111",
                   "acct-a", "desk-a", "https://push.example/device", 9_000_000_000_000,
                   pending='{"a":"task-a"}', due_at=500)
        self.flush = digest_items("pm_push_device", "1")
        self.claim = sql_of(PUSH / "transport.rs", "UPDATE pm_push_digest_transport SET state='unknown'")
        self.finish = sql_of(PUSH / "transport.rs", "UPDATE pm_push_digest_transport SET provider_result=?1")

    def batch(self):
        self.db.execute(self.flush, (30500, "desk-a", 500, 500, 500)).fetchall()
        return self.db.execute("SELECT * FROM pm_push_digest_transport ORDER BY rowid DESC LIMIT 1").fetchone()

    def test_paused_digest_resumes_as_a_durable_batch(self):
        self.db.execute("UPDATE pm_push_device SET pending='{}',due_at=NULL,pause_due=?,pause_due_retry_at=400 WHERE session_digest='sid'", ('{"a":"task-a"}',))
        missing = fill(sql_of(PUSH / "digest.rs", "SELECT json_group_object(j.key,j.value) FROM json_each(?4)"), "1", "pm_push_device", "pm_push_device")
        sql = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET pause_due=?"), "pm_push_device", "1", missing=missing)
        args = ("{}", 0, 0, '{"a":"task-a"}', 1, 1, 30500,
                "sid", "desk-a", 500, 500, '{"a":"task-a"}', 0)
        result = self.db.execute(sql, args).fetchone()
        self.assertEqual(result["digest_only"], 1)
        row = self.db.execute("SELECT pause_due,pause_summary,inflight_ready FROM pm_push_device").fetchone()
        self.assertEqual((json.loads(row["pause_due"]),json.loads(row["pause_summary"]),row["inflight_ready"]),
                         ({}, {"a":"task-a"}, 0))
        batch = self.db.execute("SELECT scope,state FROM pm_push_digest_transport").fetchone()
        self.assertEqual((json.loads(batch["scope"]), batch["state"]), ({"a":"task-a"}, "queued"))

    def test_paused_pending_summary_is_captured_once(self):
        self.db.execute("UPDATE pm_push_device SET pending='{}',due_at=NULL,paused_pending=?,pause_retry_at=400 WHERE session_digest='sid'", ('{"a":"task-a"}',))
        path = PUSH / "digest.rs"
        candidates = sql_of(path, "SELECT value,0 AS age,CAST(key AS INTEGER) AS position FROM json_each(CASE WHEN")
        sql = fill(sql_of(path, "UPDATE {} SET paused_items=?1,paused_pending=?2"), "pm_push_device", "1",
                   waiting=bounded_items(candidates, "max(item_overflow,?28)"))
        args = ("[]", "{}", 0, '{"a":"task-a"}', 1, 1, 30500, 0, "accepted", 1,
                "accepted", "accepted", 1, "accepted", 120500, 1, "[]", 0, 0,
                "sid", "desk-a", 500, 500, 400, "[]", '{"a":"task-a"}', 0, 0, 0)
        self.assertEqual(self.db.execute(sql, args).fetchone()["digest_only"], 1)
        self.assertEqual(self.db.execute(sql, args).fetchall(), [])
        batch = self.db.execute("SELECT scope,state FROM pm_push_digest_transport").fetchone()
        self.assertEqual((json.loads(batch["scope"]), batch["state"]), ({"a":"task-a"}, "queued"))
        self.assertEqual(self.db.execute("SELECT inflight_ready FROM pm_push_device").fetchone()[0], 0)

    def test_two_due_batches_keep_ids_before_and_after_pause_release(self):
        move = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET pause_due=(SELECT json_group_object"), "pm_push_device")
        for due in (100, 200):
            self.db.execute("UPDATE pm_push_device SET pending=?,due_at=?,pause_recover=1 WHERE session_digest='sid'", ('{"a":"task-a"}', due))
            self.assertEqual(self.db.execute(move, (500, "desk-a", 500, 500, 500)).rowcount, 1)
        held = self.db.execute("SELECT id,due_at,state,scope FROM pm_push_digest_transport ORDER BY due_at").fetchall()
        self.assertEqual([r["due_at"] for r in held], [100, 200])
        self.assertEqual([r["state"] for r in held], ["held", "held"])
        self.assertNotEqual(held[0]["id"], held[1]["id"])
        missing = fill(sql_of(PUSH / "digest.rs", "SELECT json_group_object(j.key,j.value) FROM json_each(?4)"), "1", "pm_push_device", "pm_push_device")
        release = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET pause_due=?"), "pm_push_device", "1", missing=missing)
        args = ("{}", 0, 0, '{"a":"task-a"}', 1, 1, 30500,
                "sid", "desk-a", 500, 500, '{"a":"task-a"}', 0)
        self.assertEqual(self.db.execute(release, args).fetchone()["digest_only"], 1)
        after = self.db.execute("SELECT id,due_at,state FROM pm_push_digest_transport ORDER BY due_at").fetchall()
        self.assertEqual([(r["id"], r["due_at"], r["state"]) for r in after],
                         [(r["id"], r["due_at"], "queued") for r in held])

    def test_claim_reads_only_matching_ticket_and_subscription(self):
        first = self.batch()
        sql = sql_of(PUSH / "route.rs", "SELECT id FROM pm_push_digest_transport t WHERE trusted=?1")
        items = json.dumps([{"kind":"accepted","ticketId":"task-a"}])
        self.assertEqual(self.db.execute(sql, (1, "sid", "desk-a", items, 1, "{}")).fetchone()[0], first["id"])
        self.assertEqual(self.db.execute(sql, (0, "sid", "desk-a", items, 1, "{}")).fetchall(), [])
        self.assertEqual(self.db.execute(sql, (1, "sid", "desk-a", "[]", 1, "{}")).fetchall(), [])
        summary = json.dumps({"a":"task-a"})
        self.assertEqual(self.db.execute(sql, (1, "sid", "desk-a", "[]", 0, summary)).fetchone()[0], first["id"])

    def test_expired_renewal_never_reactivates_old_batch(self):
        first = self.batch()
        self.db.execute("UPDATE pm_push_device SET expires_at=100")
        self.db.execute("UPDATE pm_push_device SET expires_at=9000000000000")
        self.assertIsNone(self.db.execute("SELECT id FROM pm_push_digest_transport WHERE id=?", (first["id"],)).fetchone())
        self.assertEqual(self.db.execute(self.claim, (900, 1, "sid", "https://push.example/device")).fetchall(), [])

    def test_endpoint_takeover_cannot_receive_deleted_sessions_batch(self):
        endpoint = "https://push.example/browser"
        add_legacy(self.db, "old", "desk-a", endpoint, 9000000000000, pending='{"a":"task-a"}', due_at=500)
        self.db.execute(digest_items("pm_push", "0"), (30500, "desk-a", 500, 500, 500)).fetchall()
        old = self.db.execute(self.claim, (600, 0, "old", endpoint)).fetchone()
        self.assertEqual(old["attempt"], 1)
        self.db.execute("DELETE FROM browser_sessions WHERE digest='old'")
        add_legacy(self.db, "new", "desk-a", endpoint, 9000000000000)
        self.assertEqual(self.db.execute(self.finish, ("queued", 700, 650, old["id"], 1)).rowcount, 0)
        self.assertEqual(self.db.execute(self.claim, (800, 0, "new", endpoint)).fetchall(), [])

    def test_changed_endpoint_drops_old_batch_and_late_result(self):
        first = self.batch()
        self.db.execute(self.claim, (600, 1, "sid", "https://push.example/device")).fetchall()
        self.db.execute("UPDATE pm_push_device SET endpoint='https://push.example/new' WHERE session_digest='sid'")
        self.assertEqual(self.db.execute("SELECT count(*) FROM pm_push_digest_transport").fetchone()[0], 0)
        self.assertEqual(self.db.execute(self.finish, ("accepted", 900, 800, first["id"], 1)).rowcount, 0)
        self.assertEqual(self.db.execute(self.claim, (900, 1, "sid", "https://push.example/new")).fetchall(), [])

    def test_pause_release_filters_remaining_and_acknowledges_valid_part(self):
        move = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET pause_due=(SELECT json_group_object"), "pm_push_device")
        self.db.execute("UPDATE pm_push_device SET pending=?,due_at=100,pause_recover=1 WHERE session_digest='sid'", ('{"a":"task-a","b":"task-b"}',))
        self.db.execute(move, (500, "desk-a", 500, 500, 500))
        first = self.db.execute("SELECT id FROM pm_push_digest_transport").fetchone()[0]
        # A previous, unacknowledged summary may still contain b; it must not
        # reintroduce b after this batch's current preferences filtered it out.
        self.db.execute("UPDATE pm_push_device SET pause_summary=? WHERE session_digest='sid'", ('{"old":"task-b"}',))
        missing = fill(sql_of(PUSH / "digest.rs", "SELECT json_group_object(j.key,j.value) FROM json_each(?4)"), "1", "pm_push_device", "pm_push_device")
        release = fill(sql_of(PUSH / "digest.rs", "UPDATE {} SET pause_due=?"), "pm_push_device", "1", missing=missing)
        args = ("{}", 0, 0, '{"a":"task-a"}', 1, 1, 30500,
                "sid", "desk-a", 500, 500, '{"a":"task-a","b":"task-b"}', 0)
        self.db.execute(release, args).fetchall()
        batch = self.db.execute("SELECT scope,remaining,state FROM pm_push_digest_transport WHERE id=?", (first,)).fetchone()
        self.assertEqual(json.loads(batch["scope"]), {"a":"task-a", "b":"task-b"})
        self.assertEqual((json.loads(batch["remaining"]), batch["state"]), ({"a":"task-a"}, "queued"))
        body = json.dumps({"digestBatchIds":[first], "items":[], "pauseSummary":{"a":"task-a"}})
        self.db.execute("UPDATE pm_push_device SET inflight_id='c',inflight_version='v',inflight_body=?", (body,))
        remaining = sql_of(PUSH / "device.rs", "typeof(j.value)='text' AND (NOT EXISTS").replace("TABLE_NAME", "pm_push_device")
        ack = (sql_of(PUSH / "device.rs", "UPDATE pm_push_digest_transport SET\n      state=CASE")
               .replace("{table}", "pm_push_device").replace("{remaining}", remaining))
        self.assertEqual(self.db.execute(ack, ("sid", "desk-a", "c", 700, "v", 1, "[]")).rowcount, 1)
        self.assertEqual(self.db.execute("SELECT state FROM pm_push_digest_transport WHERE id=?", (first,)).fetchone()[0], "acknowledged")

    def test_history_cleanup_removes_old_unknown_without_rearming(self):
        old = self.batch()
        self.db.execute(self.claim, (600, 1, "sid", "https://push.example/device")).fetchall()
        self.db.execute("UPDATE pm_push_digest_transport SET updated_at=10 WHERE id=?", (old["id"],))
        cleanup = sql_of(SERVICE / "notices" / "delivery.rs", "DELETE FROM pm_push_digest_transport WHERE id IN")
        self.assertEqual(self.db.execute(cleanup, (11,)).rowcount, 1)
        self.assertEqual(self.db.execute(self.claim, (90000, 1, "sid", "https://push.example/device")).fetchall(), [])
        self.assertEqual(self.db.execute("SELECT inflight_ready FROM pm_push_device").fetchone()[0], 0)

    def test_capture_failure_rolls_back_the_due_queue(self):
        self.db.execute("CREATE TRIGGER fail_digest BEFORE INSERT ON pm_push_digest_transport BEGIN SELECT RAISE(ABORT, 'fail'); END")
        with self.assertRaises(sqlite3.IntegrityError):
            self.batch()
        row = self.db.execute("SELECT pending,due_at,items FROM pm_push_device WHERE session_digest='sid'").fetchone()
        self.assertEqual((row["pending"], row["due_at"], row["items"]), ('{"a":"task-a"}', 500, '[]'))
        self.assertEqual(self.db.execute("SELECT count(*) FROM pm_push_digest_transport").fetchone()[0], 0)

    def test_snapshot_retry_and_late_result_are_scoped_to_attempt(self):
        first = self.batch()
        self.assertEqual(json.loads(first["scope"]), {"a": "task-a"})
        args = (600, 1, "sid", "https://push.example/device")
        claimed = self.db.execute(self.claim, args).fetchall()
        self.assertEqual((claimed[0]["id"], claimed[0]["attempt"]), (first["id"], 1))
        # A definite 503 is retryable. The old attempt cannot finish twice.
        self.assertEqual(self.db.execute(self.finish, ("queued", 700, 600, first["id"], 1)).rowcount, 1)
        self.assertEqual(self.db.execute(self.claim, (699, *args[1:])).fetchall(), [])
        second = self.db.execute(self.claim, (700, *args[1:])).fetchone()
        self.assertEqual(second["attempt"], 2)
        self.assertEqual(self.db.execute(self.finish, ("accepted", 900, 800, first["id"], 1)).rowcount, 0)
        self.assertEqual(self.db.execute(self.finish, ("accepted", 900, 800, first["id"], 2)).rowcount, 1)
        self.assertEqual(self.db.execute(self.claim, (1000, *args[1:])).fetchall(), [])

    def test_delayed_ack_only_marks_its_snapshot(self):
        first = self.batch()
        self.db.execute(self.claim, (600, 1, "sid", "https://push.example/device")).fetchall()
        body = json.dumps({"digestBatchIds": [first["id"]], "items": [
            {"kind": "accepted", "ticketId": "task-a"}]})
        self.db.execute("UPDATE pm_push_device SET inflight_id='old',inflight_version='v1',inflight_body=?,pending=?,due_at=500 WHERE session_digest='sid'", (body, '{"b":"task-b"}'))
        newer = self.batch()
        remaining = sql_of(PUSH / "device.rs", "typeof(j.value)='text' AND (NOT EXISTS").replace("TABLE_NAME", "pm_push_device")
        ack = (sql_of(PUSH / "device.rs", "UPDATE pm_push_digest_transport SET\n      state=CASE")
               .replace("{table}", "pm_push_device").replace("{remaining}", remaining))
        self.assertEqual(self.db.execute(ack, ("sid", "desk-a", "old", 700, "v1", 1, "[]")).rowcount, 1)
        states = {row["id"]: row["state"] for row in self.db.execute("SELECT id,state FROM pm_push_digest_transport")}
        self.assertEqual(states, {first["id"]: "acknowledged", newer["id"]: "queued"})
        self.assertEqual(self.db.execute(self.finish, ("accepted", 800, 700, first["id"], 1)).rowcount, 1)
        after = {r["id"]: (r["state"], r["provider_result"], r["attempt"]) for r in
                 self.db.execute("SELECT id,state,provider_result,attempt FROM pm_push_digest_transport")}
        self.assertEqual(after, {first["id"]: ("acknowledged", "accepted", 1), newer["id"]: ("queued", "unattempted", 0)})
        self.assertEqual(self.db.execute(self.finish, ("accepted", 800, 700, first["id"], 1)).rowcount, 0)
        self.assertEqual(self.db.execute(ack, ("sid", "desk-a", "old", 700, "stale", 1, "[]")).rowcount, 0)

    def test_summary_ack_binds_its_original_batch(self):
        first = self.batch()
        body = json.dumps({"digestBatchIds":[first["id"]], "items":[], "pauseSummary":{"a":"task-a"}})
        self.db.execute("UPDATE pm_push_device SET inflight_id='c',inflight_version='v',inflight_body=?", (body,))
        remaining = sql_of(PUSH / "device.rs", "typeof(j.value)='text' AND (NOT EXISTS").replace("TABLE_NAME", "pm_push_device")
        ack = (sql_of(PUSH / "device.rs", "UPDATE pm_push_digest_transport SET\n      state=CASE")
               .replace("{table}", "pm_push_device").replace("{remaining}", remaining))
        self.assertEqual(self.db.execute(ack, ("sid", "desk-a", "c", 700, "v", 1, "[]")).rowcount, 1)
        self.assertEqual(self.db.execute("SELECT state FROM pm_push_digest_transport").fetchone()[0], "acknowledged")

    def test_ack_before_provider_reply_preserves_both_results(self):
        for partial in (False, True):
            for result in ("accepted", "queued", "unknown"):
                with self.subTest(partial=partial, result=result):
                    self.check_early_ack(partial, result)

    def check_early_ack(self, partial, result):
        self.db.execute("UPDATE pm_push_device SET pending=?,due_at=500", ('{"a":"task-a","b":"task-b"}',))
        batch = self.batch()
        args = (1, "sid", "https://push.example/device")
        self.assertEqual(self.db.execute(self.claim, (600, *args)).fetchone()["id"], batch["id"])
        items = [{"kind":"accepted", "ticketId":"task-a"}, {"kind":"accepted", "ticketId":"task-b"}]
        body = json.dumps({"digestBatchIds":[batch["id"]], "items":items})
        self.db.execute("UPDATE pm_push_device SET inflight_id='c',inflight_version='v',inflight_body=?", (body,))
        remaining = sql_of(PUSH / "device.rs", "typeof(j.value)='text' AND (NOT EXISTS").replace("TABLE_NAME", "pm_push_device")
        ack = (sql_of(PUSH / "device.rs", "UPDATE pm_push_digest_transport SET\n      state=CASE")
               .replace("{table}", "pm_push_device").replace("{remaining}", remaining))
        failed = json.dumps(items[1:] if partial else [])
        self.assertEqual(self.db.execute(ack, ("sid", "desk-a", "c", 650, "v", 1, failed)).rowcount, 1)
        before = self.db.execute("SELECT * FROM pm_push_digest_transport WHERE id=?", (batch["id"],)).fetchone()
        self.assertEqual(json.loads(before["remaining"]), {"b":"task-b"} if partial else {})
        self.assertEqual(self.db.execute(self.finish, (result, 800, 700, batch["id"], 2)).rowcount, 0)
        self.assertEqual(self.db.execute(self.finish, (result, 800, 700, batch["id"], 1)).rowcount, 1)
        self.assertEqual(self.db.execute(self.finish, ("queued", 900, 750, batch["id"], 1)).rowcount, 0)
        after = self.db.execute("SELECT * FROM pm_push_digest_transport WHERE id=?", (batch["id"],)).fetchone()
        expected = "pending_ack" if result == "queued" else result
        self.assertEqual(after["state"], expected if partial else "acknowledged")
        self.assertEqual(after["provider_result"], result)
        self.assertEqual(after["attempt"], 1)
        for key in ("remaining", "scope", "due_at", "next_at"):
            self.assertEqual(after[key], before[key])
        self.assertEqual(self.db.execute(self.claim, (9000000000000, *args)).fetchall(), [])

    def test_partial_ack_keeps_only_failed_items_for_next_claim(self):
        self.check_partial_ack("accepted")

    def test_partial_ack_after_timeout_never_invents_provider_acceptance(self):
        self.check_partial_ack("unknown")

    def test_partial_ack_after_503_stops_batch_retry(self):
        self.check_partial_ack("queued")

    def check_partial_ack(self, result):
        self.db.execute("UPDATE pm_push_device SET pending=? WHERE session_digest='sid'", ('{"a":"task-a","b":"task-b"}',))
        first = self.batch()
        args = (1, "sid", "https://push.example/device")
        claimed = self.db.execute(self.claim, (600, *args)).fetchone()
        self.assertEqual(claimed["id"], first["id"])
        self.assertEqual(self.db.execute(self.finish, (result, 650, 620, first["id"], 1)).rowcount, 1)
        items = [{"kind":"accepted", "ticketId":"task-a"}, {"kind":"accepted", "ticketId":"task-b"}]
        body = json.dumps({"digestBatchIds":[first["id"]], "items":items})
        self.db.execute("UPDATE pm_push_device SET inflight_id='c1',inflight_version='v1',inflight_body=?", (body,))
        remaining = sql_of(PUSH / "device.rs", "typeof(j.value)='text' AND (NOT EXISTS").replace("TABLE_NAME", "pm_push_device")
        ack = (sql_of(PUSH / "device.rs", "UPDATE pm_push_digest_transport SET\n      state=CASE")
               .replace("{table}", "pm_push_device").replace("{remaining}", remaining))
        self.db.execute(ack, ("sid", "desk-a", "c1", 700, "v1", 1, json.dumps(items[1:])))
        row = self.db.execute("SELECT state,remaining,scope FROM pm_push_digest_transport").fetchone()
        self.assertEqual((row["state"], json.loads(row["remaining"])), (result if result != "queued" else "pending_ack", {"b":"task-b"}))
        self.assertEqual(json.loads(row["scope"]), {"a":"task-a", "b":"task-b"})
        self.assertEqual(self.db.execute(self.claim, (750, *args)).fetchall(), [])
        self.assertEqual(self.db.execute(self.finish, ("queued", 800, 760, first["id"], 1)).rowcount, 0)
        body = json.dumps({"digestBatchIds":[first["id"]], "items":items[1:]})
        self.db.execute("UPDATE pm_push_device SET inflight_id='c2',inflight_version='v2',inflight_body=?", (body,))
        self.db.execute(ack, ("sid", "desk-a", "c2", 800, "v2", 1, "[]"))
        self.assertEqual(self.db.execute("SELECT state FROM pm_push_digest_transport").fetchone()[0], "acknowledged")

        row = self.db.execute("SELECT provider_result,remaining FROM pm_push_digest_transport").fetchone()
        self.assertEqual((row["provider_result"], json.loads(row["remaining"])), (result, {}))

    def test_unknown_restart_new_batch_and_revocation(self):
        first = self.batch()
        self.db.execute(self.claim, (600, 1, "sid", "https://push.example/device")).fetchall()
        # An unknown attempt remains unknown on restart; a later delivery has a new identity.
        self.assertEqual(self.db.execute(self.claim, (90000, 1, "sid", "https://push.example/device")).fetchall(), [])
        self.db.execute("UPDATE pm_push_device SET pending=?,due_at=500 WHERE session_digest='sid'", ('{"b":"task-b"}',))
        newer = self.batch()
        self.assertNotEqual(first["id"], newer["id"])
        self.assertEqual(json.loads(newer["scope"]), {"b": "task-b"})
        self.db.execute("DELETE FROM pm_push_device WHERE session_digest='sid'")
        self.assertEqual(self.db.execute("SELECT count(*) FROM pm_push_digest_transport").fetchone()[0], 0)
        self.assertEqual(self.db.execute(self.finish, ("accepted", 1000, 900, first["id"], 1)).rowcount, 0)


if __name__ == "__main__":
    unittest.main()
