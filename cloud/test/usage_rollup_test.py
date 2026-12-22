"""Validate the SQL migration, isolation, price snapshot, and full-day index."""
from pathlib import Path
import re
import sqlite3
import time
import unittest

CLOUD = Path(__file__).resolve().parents[1]
DAY = 86_400_000
START = 21_000 * DAY


def database():
    db = sqlite3.connect(":memory:")
    db.execute("PRAGMA foreign_keys = ON")
    for path in sorted((CLOUD / "migrations").glob("*.sql")):
        if path.name.startswith("0009"):
            db.executemany("INSERT INTO accounts VALUES(?,?,0)", [("owner", "1"), ("other", "2")])
            db.execute(
                "INSERT INTO model_requests (id,account_id,model,started_ms,status,input_tokens,output_tokens) VALUES ('old','owner','demo',?,200,8,4)",
                (START,),
            )
        db.executescript(path.read_text())
    return db


def usage_query():
    source = (CLOUD / "src/service/console_data.rs").read_text()
    return re.search(r'const USAGE_ROWS: &str = "([^"]+)";', source).group(1)


class UsageRollup(unittest.TestCase):
    def test_migration_backfill_settlement_and_account_isolation(self):
        db = database()
        # Quota rejection belongs in the requests page but consumes no usage.
        db.executemany(
            "INSERT INTO model_requests (id,account_id,model,started_ms,device_id,source,price_snapshot,admitted) VALUES (?,?, 'demo',?, 'laptop','terminal',?,?)",
            [("new", "owner", START+12, '{"input":4}', 1),
             ("reject", "owner", START+13, '{"input":4}', 0),
             ("private", "other", START+14, '{"input":8}', 1)],
        )
        db.execute("UPDATE model_requests SET status=200,finish='completed',cost_micros=32,input_tokens=8,output_tokens=5 WHERE id='new'")
        db.execute("UPDATE model_requests SET finish='completed' WHERE id='new'")
        db.execute("DELETE FROM model_requests WHERE account_id='owner'")
        rows = db.execute(usage_query(), ("owner", START, START+DAY, START, START+DAY)).fetchall()
        self.assertEqual(sum(row[5] for row in rows), 2)
        self.assertEqual(sum(row[6] for row in rows), 2)
        self.assertEqual(sum(row[12] for row in rows), 32)
        self.assertEqual(sum(row[13] for row in rows), 1)
        self.assertEqual(db.execute("SELECT count(*) FROM model_usage_daily WHERE account_id='other'").fetchone()[0], 1)
        columns = [row[1] for row in db.execute("PRAGMA table_info(model_requests)")]
        self.assertTrue({"price_version", "elapsed_ms", "first_output_ms"}.issubset(columns))
        self.assertFalse({"prompt", "answer", "endpoint", "key"}.intersection(columns))

    def test_partial_days_are_neither_doubled_nor_dropped(self):
        db = database()
        db.executemany("INSERT INTO model_requests (id,account_id,model,started_ms) VALUES (?,'owner','demo',?)",
                       [(str(n), at) for n, at in enumerate([START + 1, START + DAY, START + DAY + 10])])
        query = usage_query()
        rows = db.execute(query, ("owner", START+1, START+DAY+11, START+DAY, START+DAY)).fetchall()
        self.assertEqual(sum(row[5] for row in rows), 3)
        rows = db.execute(query, ("owner", START+1, START+2*DAY, START+DAY, START+2*DAY)).fetchall()
        self.assertEqual(sum(row[5] for row in rows), 3)

    def test_atomic_quota_admission_sql(self):
        from concurrent.futures import ThreadPoolExecutor
        from tempfile import TemporaryDirectory

        source = (CLOUD / "src/service/gateway.rs").read_text()
        sql = re.search(r'const RESERVE_WITH_WINDOWS: &str = "([^"]+)";', source).group(1)
        with TemporaryDirectory() as directory:
            filename = str(Path(directory) / "quota.sqlite")
            connection = sqlite3.connect(filename)
            schema = database()
            schema.backup(connection)
            connection.execute("PRAGMA journal_mode=WAL")
            connection.commit()
            connection.close()

            def attempt(index):
                with sqlite3.connect(filename, timeout=30) as worker:
                    result = worker.execute(
                        sql,
                        (f"quota-{index}", "owner", "demo", "openai-completions",
                         START + 100, None, "terminal", 1, "v1", '{"input":4}', 100,
                         START, 200, START+10, 4, START, 100, START, 100, 0, 1, None),
                    ).fetchone()
                    return result

            with ThreadPoolExecutor(max_workers=12) as executor:
                results = list(executor.map(attempt, range(100)))
            self.assertEqual(results.count((1,None)),4)
            self.assertEqual(results.count((0,"five_hour")),96)

    def test_push_opt_in_does_not_transfer_to_a_new_session(self):
        db = database()
        db.executemany("INSERT INTO browser_sessions(digest,account_id,expires_at) VALUES(?,?,?)",
                       [("first", "owner", START+10_000),("second", "other", START+10_000)])
        db.execute("INSERT INTO pm_push(session_digest,desk,endpoint,expires_at) VALUES('first','d','fixture-endpoint',?)",
                   (START+10_000,))
        db.execute("INSERT INTO model_quota_push(session_digest,opted_at) VALUES('first',?)",(START,))
        query = (CLOUD / "src/service/push.rs").read_text()
        wake = re.search(r'stmt\(&db, "([^"]*UPDATE model_quota_push[^"]+)"', query, re.MULTILINE).group(1)
        self.assertEqual(db.execute(wake,(START-1,"d","owner",START,START)).fetchall(),[])
        self.assertEqual(db.execute(wake,(START,"d","other",START,START)).fetchall(),[])
        self.assertEqual(db.execute(wake,(START,"d","owner",START,START)).fetchall(),
                         [("first","fixture-endpoint")])
        self.assertEqual(db.execute(wake,(START+1,"d","owner",START,START)).fetchall(),[])
        db.execute("UPDATE pm_push SET session_digest='second' WHERE session_digest='first'")
        self.assertEqual(db.execute("SELECT count(*) FROM model_quota_push").fetchone()[0],0)

    def test_native_sqlite_100k_full_day_history(self):
        db = database()
        db.executemany(
            "INSERT INTO model_requests (id,account_id,model,started_ms) VALUES (?,'owner',?,?)",
            [(f"generated-{n}", f"model-{n % 8}", START + (n % 30) * DAY + n)
             for n in range(100_000)],
        )
        started = time.perf_counter()
        rows = db.execute(usage_query(), ("owner", START, START+30*DAY, START, START+30*DAY)).fetchall()
        self.assertEqual(sum(row[5] for row in rows), 100_001)
        print(f"SQLite 100k full-day query: {(time.perf_counter() - started) * 1000:.1f} ms")


if __name__ == "__main__":
    unittest.main()
