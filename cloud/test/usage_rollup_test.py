"""Validate the SQL migration, isolation, price snapshot, and full-day index."""
from contextlib import closing
from pathlib import Path
import re
import sqlite3
import time
import unittest

CLOUD = Path(__file__).resolve().parents[1]
DAY = 86_400_000
START = 21_000 * DAY


def database(web_search=True):
    db = sqlite3.connect(":memory:")
    db.execute("PRAGMA foreign_keys = ON")
    for path in sorted((CLOUD / "migrations").glob("*.sql")):
        if not web_search and path.name.startswith(("0024", "0028")):
            continue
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

    def test_web_search_upgrade_preserves_history_and_backfills_zero(self):
        db = database(web_search=False)
        db.execute(
            "INSERT INTO model_requests (id,account_id,model,api,started_ms,device_id,source,api_key_id,status,input_tokens,output_tokens) "
            "VALUES ('history','owner','demo','openai-completions',?,'laptop','terminal','key-old',200,8,4)",
            (START + 100,),
        )
        db.execute(
            "UPDATE model_requests SET finish='completed',cost_micros=12345 WHERE id='history'"
        )
        before = db.execute(
            "SELECT requests,succeeded,input_tokens,output_tokens,cost_micros,unknown_cost FROM model_usage_daily "
            "WHERE account_id='owner' AND model='demo' AND api='openai-completions' AND device='laptop' AND source='terminal'"
        ).fetchone()
        self.assertEqual(before, (1, 1, 8, 4, 12345, 0))
        db.executescript((CLOUD / "migrations/0024_web_search.sql").read_text())
        after = db.execute(
            "SELECT requests,succeeded,input_tokens,output_tokens,cost_micros,unknown_cost,"
            "search_uses,search_cost_micros,unknown_search,api_key FROM model_usage_daily "
            "WHERE account_id='owner' AND model='demo' AND api='openai-completions' AND device='laptop' AND source='terminal'"
        ).fetchone()
        self.assertEqual(after[:6], before)
        self.assertEqual(after[6:], (0, 0, 0, ''))
        self.assertEqual(
            db.execute(
                "SELECT cost_micros,search_requested,search_uses,search_cost_micros FROM model_requests WHERE id='history'"
            ).fetchone(),
            (12345, 0, 0, 0),
        )
        self.assertEqual(
            db.execute(
                "SELECT cost_micros,search_requested,search_uses,search_cost_micros FROM model_requests WHERE id='old'"
            ).fetchone(),
            (None, 0, 0, 0),
        )
        db.executescript((CLOUD / "migrations/0028_search_fee_completeness.sql").read_text())
        rows = db.execute(usage_query(), ("owner", START, START+DAY, START, START+DAY)).fetchall()
        self.assertEqual(sum(row[12] for row in rows), 12345)
        self.assertEqual(sum(row[14] for row in rows), 0)
        self.assertEqual(sum(row[15] for row in rows), 0)
        self.assertEqual(sum(row[16] for row in rows), 0)

    def test_search_reservation_is_unknown_until_settlement(self):
        db = database()
        source = (CLOUD / "src/service/gateway.rs").read_text()
        sql = re.search(r'const RESERVE_WITH_WINDOWS: &str = "([^"]+)";', source).group(1)
        result = db.execute(
            sql,
            ("search-1", "owner", "demo", "openai-completions",
             START + 100, None, "terminal", 1, "v1",
             '{"input":4,"searchCostPer1000":10}', 10000,
             START, 200, START+10, 50000, START, 50000, START, 50000,
             1, 10000, None, 1),
        ).fetchone()
        self.assertEqual(result, (1, None))
        self.assertEqual(
            db.execute(
                "SELECT search_requested,search_uses,search_cost_micros FROM model_requests WHERE id='search-1'"
            ).fetchone(),
            (1, None, None),
        )
        rollup = (
            "SELECT requests,unknown_cost,search_uses,search_cost_micros,unknown_search "
            "FROM model_usage_daily WHERE account_id='owner' AND model='demo' "
            "AND api='openai-completions' AND device='' AND source='terminal' AND api_key=''"
        )
        self.assertEqual(db.execute(rollup).fetchone(), (1, 1, 0, 0, 1))
        db.execute(
            "UPDATE model_requests SET status=200,finish='completed',cost_micros=14700,"
            "input_tokens=8,output_tokens=4,search_uses=1,search_cost_micros=10000 WHERE id='search-1'"
        )
        self.assertEqual(db.execute(rollup).fetchone(), (1, 0, 1, 10000, 0))

    def test_search_usage_rollup_unknown_and_key_dimensions(self):
        db = database()
        db.execute("INSERT INTO accounts VALUES('searcher','3',0)")
        insert = (
            "INSERT INTO model_requests (id,account_id,model,api,started_ms,device_id,source,"
            "api_key_id,admitted,search_requested) VALUES (?,?,?,?,?,?,?,?,?,?)"
        )
        db.execute(insert, ("s1", "searcher", "demo", "openai-completions", START + 10,
                            "laptop", "api_key", "key1", 1, 1))
        db.execute(insert, ("s2", "searcher", "demo", "openai-completions", START + 20,
                            "laptop", "api_key", "key1", 1, 1))
        db.execute(insert, ("s3", "searcher", "demo", "openai-completions", START + 30,
                            "laptop", "api_key", "key2", 1, 1))
        db.execute(insert, ("s4", "searcher", "demo", "openai-completions", START + 40,
                            "phone", "terminal", None, 1, 0))
        db.execute(insert, ("s5", "other", "demo", "openai-completions", START + 50,
                            "laptop", "api_key", "key1", 1, 1))
        db.execute(insert, ("s6", "searcher", "demo", "openai-completions", START + 60,
                            "laptop", "api_key", "key1", 0, 1))
        settle = (
            "UPDATE model_requests SET status=?,finish=?,error_class=?,input_tokens=?,output_tokens=?,"
            "cost_micros=?,search_uses=?,search_cost_micros=? WHERE id=?"
        )
        db.execute(settle, (200, "completed", None, 8, 4, 14700, 1, 10000, "s1"))
        db.execute(settle, (504, "timeout", "upstream_timeout", None, None, None, None, None, "s2"))
        db.execute(settle, (200, "completed", None, 8, 4, 14700, 1, 10000, "s3"))
        db.execute(settle, (200, "completed", None, 1000, 1000, 4700, 0, 0, "s4"))
        db.execute(settle, (200, "completed", None, 8, 4, 14700, 1, 10000, "s5"))
        db.execute(settle, (403, "rejected", "api_key_denied", None, None, 0, 0, 0, "s6"))

        rows = db.execute(usage_query(), ("searcher", START, START+DAY, START, START+DAY)).fetchall()
        self.assertEqual(len(rows), 3)
        by_key = {row[17]: row for row in rows}
        self.assertEqual(by_key["key1"][5:17],
                         (2, 1, 8, 4, 0, 0, 0, 14700, 1, 1, 10000, 1))
        self.assertEqual(by_key["key2"][5:17],
                         (1, 1, 8, 4, 0, 0, 0, 14700, 0, 1, 10000, 0))
        self.assertEqual(by_key[""][5:17],
                         (1, 1, 1000, 1000, 0, 0, 0, 4700, 0, 0, 0, 0))
        self.assertEqual(sum(row[5] for row in rows), 4)
        self.assertEqual(sum(row[12] for row in rows), 34100)
        self.assertEqual(sum(row[14] for row in rows), 2)
        self.assertEqual(sum(row[15] for row in rows), 20000)
        self.assertEqual(sum(row[16] for row in rows), 1)

        # Partial days read the raw receipts, including unknown search costs.
        raw = db.execute(usage_query(),
                         ("searcher", START+15, START+50, START+DAY, START)).fetchall()
        raw_by_key = {row[17]: row for row in raw}
        self.assertEqual(len(raw), 3)
        self.assertEqual(raw_by_key["key1"][5:17],
                         (1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1))
        self.assertEqual(raw_by_key["key2"][5:17],
                         (1, 1, 8, 4, 0, 0, 0, 14700, 0, 1, 10000, 0))
        self.assertEqual(raw_by_key[""][5:17],
                         (1, 1, 1000, 1000, 0, 0, 0, 4700, 0, 0, 0, 0))

    def test_search_fee_completeness_full_and_partial_days(self):
        db = database()
        db.execute("INSERT INTO accounts VALUES('fee-test','4',0)")
        for name, model, device, uses, fee in [
            ('timeout', 'unknown', 'laptop', None, None),
            ('zero', 'zero', 'phone', 0, 0),
            ('known', 'mixed', 'laptop', 1, 10000),
            ('missing', 'mixed', 'laptop', None, None),
            ('no-price', 'no-price', 'phone', 1, None),
            ('free', 'free', 'phone', 1, 0),
            ('interrupted', 'interrupted', 'laptop', 1, 10000),
        ]:
            db.execute("INSERT INTO model_requests (id,account_id,model,started_ms,device_id,search_requested) VALUES (?,'fee-test',?,?,?,1)",
                       (name, model, START + 10, device))
            db.execute("UPDATE model_requests SET finish='completed',search_uses=?,search_cost_micros=? WHERE id=?", (uses, fee, name))
        query = usage_query()
        full = db.execute(query, ('fee-test', START, START+DAY, START, START+DAY)).fetchall()
        partial = db.execute(query, ('fee-test', START+1, START+20, START+DAY, START)).fetchall()
        self.assertEqual(full, partial)
        rows = {row[1]: row for row in full}
        self.assertEqual(rows['unknown'][14:17], (0, 0, 1))
        self.assertEqual(rows['unknown'][18:], (1, 0))
        self.assertEqual(rows['zero'][14:17], (0, 0, 0))
        self.assertEqual(rows['mixed'][14:17], (1, 10000, 1))
        self.assertEqual(rows['mixed'][18:], (1, 0))
        self.assertEqual(rows['no-price'][14:17], (1, 0, 0))
        self.assertEqual(rows['no-price'][18:], (1, 0))
        self.assertEqual(rows['free'][18:], (0, 0))
        self.assertEqual(rows['interrupted'][13:17], (1, 1, 10000, 0))
        self.assertEqual(rows['interrupted'][18:], (0, 0))

    def test_fee_completeness_migration_does_not_infer_deleted_receipts(self):
        db = database(web_search=False)
        db.executescript((CLOUD / "migrations/0024_web_search.sql").read_text())
        db.execute("INSERT INTO model_requests (id,account_id,model,started_ms) VALUES ('old2','owner','demo',?)", (START,))
        db.execute("DELETE FROM model_requests WHERE account_id='owner'")
        db.executescript((CLOUD / "migrations/0028_search_fee_completeness.sql").read_text())
        rows = db.execute(usage_query(), ('owner', START, START+DAY, START, START+DAY)).fetchall()
        self.assertEqual(rows[0][18:], (0, 2))
        db.execute("INSERT INTO model_requests (id,account_id,model,started_ms,search_requested) VALUES ('new-free','owner','demo',?,1)", (START,))
        db.execute("UPDATE model_requests SET finish='completed',search_uses=1,search_cost_micros=0 WHERE id='new-free'")
        rows = db.execute(usage_query(), ('owner', START, START+DAY, START, START+DAY)).fetchall()
        self.assertEqual(rows[0][5], 3)
        self.assertEqual(rows[0][18:], (0, 2))

    def test_partial_history_inflight_search_settles_after_migration(self):
        db = database(web_search=False)
        db.executescript((CLOUD / "migrations/0024_web_search.sql").read_text())
        db.execute("INSERT INTO model_requests (id,account_id,model,started_ms,search_requested) VALUES ('inflight','owner','demo',?,1)", (START,))
        db.execute("DELETE FROM model_requests WHERE id='old'")
        db.executescript((CLOUD / "migrations/0028_search_fee_completeness.sql").read_text())
        query = usage_query()
        args = ('owner', START, START+DAY, START, START+DAY)
        self.assertEqual(db.execute(query, args).fetchone()[18:], (1, 1))
        db.execute("UPDATE model_requests SET finish='completed',search_uses=1,search_cost_micros=0 WHERE id='inflight'")
        self.assertEqual(db.execute(query, args).fetchone()[18:], (0, 1))

    def test_hourly_periods_and_expired_partial_day(self):
        db = database()
        db.execute("INSERT INTO accounts VALUES('period','5',0)")
        hour = DAY // 24
        db.executemany(
            "INSERT INTO model_requests (id,account_id,model,started_ms) VALUES (?,'period','demo',?)",
            [(f'period-{i}', START + i * hour + hour // 2) for i in range(180 * 24)],
        )
        end = START + 180 * DAY
        now = end - DAY // 2
        sql = usage_query()

        def requests(start, stop):
            rows = db.execute(sql, ('period', start, stop, ((start+DAY-1)//DAY)*DAY, stop//DAY*DAY)).fetchall()
            return sum(row[5] for row in rows)

        for days in (7, 30, 90):
            start = end-days*DAY
            self.assertEqual(requests(start, now), (days-1)*24+12)
            self.assertEqual(requests(start-days*DAY, start-days*DAY + now-start), (days-1)*24+12)
            self.assertEqual(requests(start-days*DAY, start), days*24)
        db.execute("DELETE FROM model_requests WHERE account_id='period' AND started_ms<?", (now-31*DAY,))
        start = end-90*DAY
        self.assertEqual(requests(start-90*DAY, start-90*DAY + now-start), 2136)
        self.assertEqual(requests(start-90*DAY, start), 2160)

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
                with closing(sqlite3.connect(filename, timeout=30)) as worker, worker:
                    result = worker.execute(
                        sql,
                        (f"quota-{index}", "owner", "demo", "openai-completions",
                         START + 100, None, "terminal", 1, "v1", '{"input":4}', 100,
                         START, 200, START+10, 4, START, 100, START, 100, 0, 1, None, 0),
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
