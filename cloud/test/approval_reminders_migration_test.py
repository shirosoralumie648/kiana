"""Storage races for per-approval reminders, without a model or network."""
import sqlite3
import unittest
from pathlib import Path


class ReminderStorageTest(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.db.executescript((Path(__file__).resolve().parents[1] / "migrations/0036_approval_reminders.sql").read_text())
        self.set_sql = """INSERT INTO pm_approval_reminders (desk,task_id,request_id,instance_id,due_at,expires_at,revision) VALUES (?,?,?,?,?,?,lower(hex(randomblob(16))))
            ON CONFLICT(desk,task_id,request_id,instance_id) DO UPDATE SET due_at=excluded.due_at,
            expires_at=excluded.expires_at,revision=excluded.revision"""
        self.claim_sql = """DELETE FROM pm_approval_reminders WHERE desk=?1 AND task_id=?2
            AND request_id=?3 AND instance_id=?4 AND revision=?5 AND due_at<=?6 AND expires_at>?6"""

    def set_reminder(self, request, due, instance="v1"):
        self.db.execute(self.set_sql, ("desk", "task", request, instance, due, 1000))
        return self.db.execute("SELECT revision FROM pm_approval_reminders WHERE request_id=? AND instance_id=?", (request, instance)).fetchone()[0]

    def claim(self, request, version, at, instance="v1"):
        return self.db.execute(self.claim_sql, ("desk", "task", request, instance, version, at)).rowcount

    def test_reschedule_and_two_distinct_requests(self):
        old = self.set_reminder("first", 500)
        second = self.set_reminder("second", 500)
        new = self.set_reminder("first", 300)
        self.assertNotEqual(old, new)
        self.assertEqual(self.claim("first", old, 500), 0)
        self.assertEqual(self.claim("first", new, 300), 1)
        self.assertEqual(self.claim("first", new, 300), 0)
        self.assertEqual(self.claim("second", second, 500), 1)

    def test_stale_edit_and_delete_do_not_erase_new_schedule(self):
        source = (Path(__file__).resolve().parents[1] / "src/service/relay/reminders.rs").read_text()
        upsert = source.split('"INSERT INTO pm_approval_reminders (desk,task_id', 1)[1].split('"', 1)[0]
        upsert = "INSERT INTO pm_approval_reminders (desk,task_id" + upsert
        params = ("desk", "task", "first", "v1", 500, 1000, "", 100)
        self.assertEqual(self.db.execute(upsert, params).rowcount, 1)
        old = self.db.execute("SELECT revision FROM pm_approval_reminders").fetchone()[0]
        self.assertEqual(self.db.execute(upsert, (*params[:4], 300, 1000, old, 100)).rowcount, 1)
        self.assertEqual(self.db.execute(upsert, (*params[:4], 400, 1000, old, 100)).rowcount, 0)
        self.assertEqual(self.db.execute("DELETE FROM pm_approval_reminders WHERE desk=? AND task_id=? AND request_id=? AND instance_id=? AND revision=?", (*params[:4], old)).rowcount, 0)
        self.assertEqual(self.db.execute("SELECT due_at FROM pm_approval_reminders").fetchone()[0], 300)

    def test_lost_claim_reopens_after_lease_but_cannot_be_claimed_twice(self):
        version = self.set_reminder("first", 300)
        query = "UPDATE pm_approval_reminders SET claim_id=?,claim_until=? WHERE revision=? AND (claim_until IS NULL OR claim_until<=?)"
        self.assertEqual(self.db.execute(query, ("claim-a", 400, version, 300)).rowcount, 1)
        self.assertEqual(self.db.execute(query, ("claim-b", 430, version, 350)).rowcount, 0)
        self.assertEqual(self.db.execute(query, ("claim-b", 430, version, 401)).rowcount, 1)
        self.assertEqual(self.db.execute("DELETE FROM pm_approval_reminders WHERE revision=? AND claim_id=?", (version, "claim-a")).rowcount, 0)
        self.assertEqual(self.db.execute("DELETE FROM pm_approval_reminders WHERE revision=? AND claim_id=?", (version, "claim-b")).rowcount, 1)

    def test_active_lease_fences_edit_and_delete_until_delivery_finishes(self):
        source = (Path(__file__).resolve().parents[1] / "src/service/relay/reminders.rs").read_text()
        upsert = "INSERT INTO pm_approval_reminders (desk,task_id" + source.split('"INSERT INTO pm_approval_reminders (desk,task_id', 1)[1].split('"', 1)[0]
        delete = "DELETE FROM pm_approval_reminders WHERE desk=? AND task_id=? AND request_id=? AND instance_id=? AND revision=? AND (claim_until IS NULL OR claim_until<=?)"
        version = self.set_reminder("first", 300)
        self.db.execute("UPDATE pm_approval_reminders SET claim_id='claim',claim_until=400")
        identity = ("desk", "task", "first", "v1")
        self.assertEqual(self.db.execute(upsert, (*identity, 500, 1000, version, 350)).rowcount, 0)
        self.assertEqual(self.db.execute(delete, (*identity, version, 350)).rowcount, 0)
        self.assertEqual(self.db.execute(upsert, (*identity, 500, 1000, version, 400)).rowcount, 1)
        self.assertEqual(self.db.execute(delete, (*identity, version, 400)).rowcount, 0)
        self.assertEqual(self.db.execute("SELECT due_at FROM pm_approval_reminders").fetchone()[0], 500)

    def test_expiry_instance_and_recreation_fence(self):
        old = self.set_reminder("first", 300)
        self.assertEqual(self.claim("first", old, 1000), 0)
        self.db.execute("DELETE FROM pm_approval_reminders")
        new = self.set_reminder("first", 300)
        self.set_reminder("first", 300, "v2")
        self.assertEqual(self.claim("first", old, 300), 0)
        self.assertEqual(self.claim("first", new, 300, "v2"), 0)
        self.assertEqual(self.claim("first", new, 300), 1)


if __name__ == "__main__":
    unittest.main()
