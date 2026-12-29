"""Offline quota admission and rejection-message regression using synthetic data."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
import re
import sqlite3
import tempfile
import unittest

from usage_rollup_test import CLOUD, START, database

SQL = re.search(r'const RESERVE_WITH_WINDOWS: &str = "([^"]+)";',
                (CLOUD / 'src/service/gateway.rs').read_text()).group(1)


def reserve(db, name, amount, limits, cost=True, starts=None):
    starts = starts or (START, START, START)
    return db.execute(SQL, (name, 'other', 'demo', 'openai-completions', START + 100,
        None, 'terminal', 1, 'v1', '{}', amount if cost else None, START, 200,
        starts[0], limits[0], starts[1], limits[1], starts[2], limits[2],
        int(cost), amount if cost else 1, None, 0)).fetchone()


class QuotaReservationMessage(unittest.TestCase):
    def test_rejection_message_does_not_claim_exhaustion_or_invent_amounts(self):
        source = (CLOUD / 'src/service/gateway/logging.rs').read_text()
        body = source.split('pub(super) fn quota_failure', 1)[1].split('\n}', 1)[0]
        message = re.search(r'"message":"([^"]+)"', body).group(1)
        self.assertIn('本次请求所需额度超过', message)
        self.assertIn('窗口剩余额度', message)
        self.assertIn('金额按预占计算，次数按一次计算', message)
        self.assertNotIn('已用完', message)
        self.assertIn('在途请求结算', message)
        self.assertIn('"resetAt":window.end', body)
        self.assertIn('"Retry-After"', body)
        self.assertNotIn('remaining', body)

    def test_money_window_boundaries_and_settlement(self):
        for index, window in enumerate(('five_hour', 'weekly', 'monthly')):
            with self.subTest(window=window), closing(database()) as db:
                limits = [None] * 3
                limits[index] = 100
                self.assertEqual(reserve(db, 'first', 70, limits), (1, None))
                db.execute("UPDATE model_requests SET cost_micros=70 WHERE id='first'")
                self.assertEqual(reserve(db, 'over', 40, limits), (0, window))
                self.assertEqual(reserve(db, 'exact', 30, limits), (1, None))
                self.assertEqual(reserve(db, 'zero', 1, limits), (0, window))
                db.execute("UPDATE model_requests SET cost_micros=10 WHERE id='exact'")
                self.assertEqual(reserve(db, 'released', 20, limits), (1, None))

    def test_multiple_windows_and_request_count(self):
        with closing(database()) as db:
            self.assertEqual(reserve(db, 'first', 70, (100, 75, 200)), (1, None))
            self.assertEqual(reserve(db, 'weekly', 10, (100, 75, 200)), (0, 'weekly'))
            self.assertEqual(reserve(db, 'five', 40, (100, 75, 200)), (0, 'five_hour'))
        with closing(database()) as db:
            self.assertEqual(reserve(db, 'one', 999, (2, 3, 4), False), (1, None))
            self.assertEqual(reserve(db, 'two', 999, (2, 3, 4), False), (1, None))
            self.assertEqual(reserve(db, 'three', 999, (2, 3, 4), False), (0, 'five_hour'))
            # A later window excludes the old requests without changing the weekly count.
            self.assertEqual(reserve(db, 'new-window', 999, (2, 3, 4), False,
                                     (START + 101, START, START)), (1, None))
            self.assertEqual(reserve(db, 'week-full', 999, (2, 3, 4), False,
                                     (START + 101, START, START)), (0, 'weekly'))

    def test_concurrent_reservations_are_atomic(self):
        with tempfile.TemporaryDirectory() as tmp:
            filename = str(Path(tmp) / 'quota.sqlite')
            with closing(database()) as memory, closing(sqlite3.connect(filename)) as disk:
                memory.backup(disk)
            def attempt(name):
                with closing(sqlite3.connect(filename, timeout=10)) as db:
                    with db:
                        return reserve(db, name, 60, (100, None, None))
            with ThreadPoolExecutor(max_workers=2) as pool:
                results = list(pool.map(attempt, ('a', 'b')))
            self.assertCountEqual(results, [(1, None), (0, 'five_hour')])


if __name__ == '__main__':
    unittest.main()
