"""Exercise the production handoff SQL on isolated synthetic SQLite data."""
from pathlib import Path
import re
import sqlite3
import unittest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = (ROOT / "src/service/relay/pm_handoff.rs").read_text()


def sql(prefix):
    matches = [s for s in re.findall(r'"([^"\n]+)"', SOURCE) if s.startswith(prefix)]
    assert len(matches) == 1, (prefix, matches)
    return matches[0]


class HandoffSQL(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.db.execute("PRAGMA foreign_keys=ON")
        self.db.executescript("CREATE TABLE accounts(id TEXT PRIMARY KEY); CREATE TABLE browser_sessions(digest TEXT PRIMARY KEY,account_id TEXT,id TEXT,browser TEXT,os TEXT,last_used_at INTEGER,expires_at INTEGER);")
        self.db.executescript((ROOT / "migrations/0037_pm_draft_handoff.sql").read_text())
        self.db.executemany("INSERT INTO accounts VALUES (?)", [("a",), ("b",)])
        self.db.executemany("INSERT INTO browser_sessions(digest,account_id,id,expires_at) VALUES (?,?,?,?)", [("src", "a", "one", 1000), ("dst", "a", "two", 1000), ("other", "b", "three", 1000)])
        self.db.execute("INSERT INTO pm_draft_handoffs VALUES (?,?,?,?,?,?,?,?,?)", ("h", "a", "src", "dst", "line_  \nnext ", 1, 100, "offered", None))

    def test_claim_and_revoke_are_account_and_session_bound(self):
        claim = sql("UPDATE pm_draft_handoffs SET state='claimed'")
        self.assertEqual(self.db.execute(claim, ("h", "b", "other", 2)).rowcount, 0)
        self.assertEqual(self.db.execute(claim, ("h", "a", "src", 2)).rowcount, 0)
        self.assertEqual(self.db.execute(claim, ("h", "a", "dst", 2)).rowcount, 1)
        self.assertEqual(self.db.execute("SELECT text FROM pm_draft_handoffs").fetchone()[0], "line_  \nnext ")
        revoke = sql("UPDATE pm_draft_handoffs SET state='revoked',text='' WHERE id=?1 AND account_id=?2 AND (source=?3")
        self.assertEqual(self.db.execute(revoke, ("h", "a", "src")).rowcount, 1)
        self.assertEqual(self.db.execute(claim, ("h", "a", "dst", 2)).rowcount, 0)
        self.assertEqual(self.db.execute("SELECT text FROM pm_draft_handoffs").fetchone()[0], "")

    def test_send_fences_revocation_and_allows_only_same_request_retry(self):
        self.db.execute(sql("UPDATE pm_draft_handoffs SET state='claimed'"), ("h", "a", "dst", 2))
        send = sql("UPDATE pm_draft_handoffs SET state=CASE WHEN state='sent'")
        self.assertEqual(self.db.execute(send, ("h", "a", "dst", "request-1", 3)).rowcount, 1)
        revoke = sql("UPDATE pm_draft_handoffs SET state='revoked',text='' WHERE id=?1 AND account_id=?2 AND (source=?3")
        self.assertEqual(self.db.execute(revoke, ("h", "a", "src")).rowcount, 0)
        self.assertEqual(self.db.execute(send, ("h", "a", "dst", "request-2", 4)).rowcount, 0)
        self.assertEqual(self.db.execute(send, ("h", "a", "dst", "request-1", 4)).rowcount, 1)
        guard = sql("SELECT 1 AS present FROM pm_draft_handoffs WHERE account_id=?1 AND (source=?2 OR target=?2) AND ((expires_at>?3")
        self.assertIsNotNone(self.db.execute(guard, ("a", "src", 200)).fetchone())

    def test_expired_or_revoked_source_cannot_claim(self):
        claim = sql("UPDATE pm_draft_handoffs SET state='claimed'")
        self.assertEqual(self.db.execute(claim, ("h", "a", "dst", 100)).rowcount, 0)
        self.db.execute("DELETE FROM browser_sessions WHERE digest='src'")
        self.assertEqual(self.db.execute(claim, ("h", "a", "dst", 2)).rowcount, 0)
        self.db.execute("INSERT INTO browser_sessions(digest,account_id,id,expires_at) VALUES ('src','a','one',1000)")
        self.db.execute("DELETE FROM browser_sessions WHERE digest='dst'")
        self.assertEqual(self.db.execute(claim, ("h", "a", "dst", 2)).rowcount, 0)

    def test_offer_rechecks_both_sessions_in_the_insert(self):
        offer = sql("INSERT INTO pm_draft_handoffs(id,account_id,source,target,text,created_at,expires_at,state) SELECT")
        args = ("new", "a", "src", "dst", "draft", 3, 100)
        self.db.execute("DELETE FROM browser_sessions WHERE digest='src'")
        self.assertEqual(self.db.execute(offer, args).rowcount, 0)
        self.db.execute("INSERT INTO browser_sessions(digest,account_id,id,expires_at) VALUES ('src','a','one',1000)")
        self.db.execute("DELETE FROM browser_sessions WHERE digest='dst'")
        self.assertEqual(self.db.execute(offer, args).rowcount, 0)
        self.db.execute("INSERT INTO browser_sessions(digest,account_id,id,expires_at) VALUES ('dst','a','two',1000)")
        self.assertEqual(self.db.execute(offer, args).rowcount, 1)

    def test_expiry_and_session_ownership_are_rechecked_before_send(self):
        claim = sql("UPDATE pm_draft_handoffs SET state='claimed'")
        send = sql("UPDATE pm_draft_handoffs SET state=CASE WHEN state='sent'")
        self.assertEqual(self.db.execute(claim, ("h", "a", "dst", 2)).rowcount, 1)
        for args in [("a", "src", 3), ("b", "other", 3), ("a", "dst", 100)]:
            account, session, at = args
            self.assertEqual(self.db.execute(send, ("h", account, session, "r", at)).rowcount, 0)
        self.db.execute("DELETE FROM browser_sessions WHERE digest='src'")
        self.assertEqual(self.db.execute(send, ("h", "a", "dst", "r", 4)).rowcount, 0)

    def test_list_is_only_for_the_two_live_sessions(self):
        query = sql("SELECT h.id,h.text")
        self.db.execute("INSERT INTO browser_sessions(digest,account_id,id,expires_at) VALUES ('third','a','four',1000)")
        for args in [("a", "third", 2), ("b", "other", 2), ("a", "dst", 100)]:
            self.assertIsNone(self.db.execute(query, args).fetchone())
        self.assertEqual(self.db.execute(query, ("a", "dst", 2)).fetchone()[1], "line_  \nnext ")
        self.db.execute("DELETE FROM browser_sessions WHERE digest='src'")
        self.assertIsNone(self.db.execute(query, ("a", "dst", 2)).fetchone())

    def test_source_can_stop_after_lost_target_without_reopening_late_plan(self):
        self.db.execute("UPDATE pm_draft_handoffs SET state='sending',request_id='r',text=''")
        self.db.execute("DELETE FROM browser_sessions WHERE digest='dst'")
        plans = (ROOT / "migrations/0015_pm_archive.sql").read_text()
        self.db.execute("CREATE TABLE pm_console_plans" + plans.split("CREATE TABLE pm_console_plans")[1].split(";")[0])
        self.db.execute("INSERT INTO pm_console_plans VALUES ('desk','r','planning',2)")
        lookup = sql("SELECT request_id FROM pm_draft_handoffs")
        stop = sql("INSERT INTO pm_console_plans")
        release = sql("UPDATE pm_draft_handoffs SET state='revoked',text='' WHERE id=?1 AND account_id=?2 AND state='sending'")
        self.assertIsNone(self.db.execute(lookup, ("h", "a", "other")).fetchone())
        self.assertEqual(self.db.execute(lookup, ("h", "a", "src")).fetchone(), ("r",))
        self.assertEqual(self.db.execute(stop, ("desk", "r", 200)).rowcount, 1)
        self.assertEqual(self.db.execute(release, ("h", "a", "src")).rowcount, 1)
        self.assertEqual(self.db.execute(stop, ("desk", "r", 201)).rowcount, 0)
        self.assertEqual(self.db.execute("SELECT status FROM pm_console_plans").fetchone(), ("stopped",))
        self.assertIsNone(self.db.execute(lookup, ("h", "a", "src")).fetchone())
        guard = sql("SELECT 1 AS present FROM pm_draft_handoffs WHERE account_id=?1 AND (source=?2 OR target=?2) AND ((expires_at>?3")
        self.assertIsNone(self.db.execute(guard, ("a", "src", 202)).fetchone())
        self.db.execute("INSERT INTO pm_console_plans VALUES ('desk','done','completed',2)")
        self.assertEqual(self.db.execute(stop, ("desk", "done", 203)).rowcount, 0)

    def test_receiver_can_acknowledge_only_after_source_session_ends(self):
        self.db.execute("UPDATE pm_draft_handoffs SET state='sending',request_id='r',text=''")
        receipt = sql("UPDATE pm_draft_handoffs SET state='sent',text=''")
        ack = sql("UPDATE pm_draft_handoffs SET state='revoked',text='' WHERE id=?1 AND account_id=?2 AND state='sent'")
        self.assertEqual(self.db.execute(receipt, ("h", "a", "dst")).rowcount, 1)
        self.assertEqual(self.db.execute(ack, ("h", "a", "dst", 200)).rowcount, 0)
        self.db.execute("DELETE FROM browser_sessions WHERE digest='src'")
        self.assertEqual(self.db.execute(ack, ("h", "a", "other", 201)).rowcount, 0)
        self.assertEqual(self.db.execute(ack, ("h", "a", "dst", 201)).rowcount, 1)
        self.assertEqual(self.db.execute(ack, ("h", "a", "dst", 201)).rowcount, 0)

    def test_logout_releases_only_unsent_transfers_for_either_survivor(self):
        # Run the production cleanup and both subsequent guards in sequence.
        purge = sql("DELETE FROM pm_draft_handoffs WHERE account_id=?1")
        message = sql("SELECT 1 AS present FROM pm_draft_handoffs WHERE account_id=?1 AND (source=?2 OR target=?2) AND ((expires_at>?3")
        transfer = sql("SELECT 1 AS present FROM pm_draft_handoffs WHERE account_id=?1 AND (source=?2 OR target=?2 OR source=?3")
        pending = sql("SELECT 1 AS present FROM pm_draft_session_submissions WHERE account_id=?1 AND (session=?2 OR session=?3)")
        claim = sql("UPDATE pm_draft_handoffs SET state='claimed'")
        send = sql("UPDATE pm_draft_handoffs SET state=CASE WHEN state='sent'")
        offer = sql("INSERT INTO pm_draft_handoffs(id,account_id,source,target,text,created_at,expires_at,state) SELECT")
        self.db.execute("INSERT INTO browser_sessions(digest,account_id,id,expires_at) VALUES ('new','a','four',1000)")
        for lost, live in [('src', 'dst'), ('dst', 'src')]:
            for state in ['offered', 'claimed', 'sending', 'sent']:
                for ended in ['logout', 'expiry']:
                    with self.subTest(lost=lost, state=state, ended=ended):
                        self.db.execute("SAVEPOINT scenario")
                        started = state in ('sending', 'sent')
                        self.db.execute("UPDATE pm_draft_handoffs SET state=?,request_id=?", (state, 'r' if started else None))
                        self.assertEqual(self.db.execute(purge, ('a', 2)).rowcount, 0)
                        if ended == 'logout':
                            self.db.execute("DELETE FROM browser_sessions WHERE digest=?", (lost,))
                        else:
                            self.db.execute("UPDATE browser_sessions SET expires_at=3 WHERE digest=?", (lost,))
                        self.assertEqual(self.db.execute(purge, ('a', 3)).rowcount, int(not started))
                        self.assertEqual(self.db.execute(claim, ('h', 'a', 'dst', 4)).rowcount, 0)
                        self.assertEqual(self.db.execute(send, ('h', 'a', 'dst', 'late', 4)).rowcount, 0)
                        guard = self.db.execute(message, ('a', live, 4)).fetchone()
                        self.assertEqual(bool(guard), state == 'sending' or (state == 'sent' and live == 'src'))
                        self.assertEqual(bool(self.db.execute(transfer, ('a', live, 'new', 4)).fetchone()), started)
                        if not started:
                            self.assertEqual(self.db.execute(offer, ('new-id', 'a', live, 'new', 'new draft', 5, 105)).rowcount, 1)
                        self.db.execute("INSERT INTO pm_draft_session_submissions VALUES ('a',?,'unconfirmed')", (live,))
                        self.db.execute(purge, ('a', 6))
                        self.assertIsNotNone(self.db.execute(pending, ('a', live, 'new')).fetchone())
                        self.db.execute("ROLLBACK TO scenario")
                        self.db.execute("RELEASE scenario")

    def test_pending_submission_blocks_offer(self):
        pending = sql("SELECT 1 AS present FROM pm_draft_session_submissions WHERE account_id=?1 AND (session=?2 OR session=?3)")
        self.assertIsNone(self.db.execute(pending, ("a", "src", "dst")).fetchone())
        self.db.execute("INSERT INTO pm_draft_session_submissions VALUES ('a','dst','r')")
        self.assertIsNotNone(self.db.execute(pending, ("a", "src", "dst")).fetchone())
        self.assertIsNone(self.db.execute(pending, ("b", "other", "dst")).fetchone())


if __name__ == "__main__":
    unittest.main()
