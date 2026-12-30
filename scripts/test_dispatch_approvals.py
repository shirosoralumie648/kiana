#!/usr/bin/env python3
"""Review the live executor process from a different cwd and a second PTY."""
import json
import os
import pty
import subprocess
import threading
import time
import unittest
import test_work_team_tui as work


class Approval(unittest.TestCase):
    setUp = work.Desk.setUp
    def start(self):
        self.env.setdefault("KIANA_WORK_APPROVAL_TIMEOUT_MS", "20000")
        work.Desk.start(self)

    size = work.Desk.size
    terminate = work.Desk.terminate
    press = work.Desk.press
    expect = work.Desk.expect
    key = work.Desk.key
    tickets = work.Desk.tickets
    site_cli = work.Desk.site_cli
    linked_desk = work.Desk.linked_desk
    setup_site = work.Desk.setup_site

    def launch_ticket(self, actions=None):
        settings = self.root / "agent" / "settings.json"
        config = json.loads(settings.read_text())
        config["permissions"] = {"mode": "default"}
        if getattr(self, "deny", None):
            config["permissions"]["deny"] = self.deny
        settings.write_text(json.dumps(config))
        self.server.approval_actions = actions or [("bash", {"command": "printf APPROVED_CMD"})]
        self.server.ask_started = threading.Event()
        self.linked_desk()
        self.press("\r")
        self.assertTrue(self.server.ask_started.wait(timeout=25))

    def open_approval(self):
        view = self.expect("拒绝并说明", 8)
        for label in ("允许这一次", "请求", "Work", "工单", "原因"):
            self.assertIn(label, view)
        return view

    def wait_for_receipt(self):
        end = time.monotonic() + 30
        while time.monotonic() < end:
            row, = self.tickets()
            if row["state"] not in ("queued", "running"):
                return row
            time.sleep(.2)
        self.fail("Executor did not release its reviewed ticket")

    def audit(self):
        return "\n".join(path.read_text(errors="ignore") for path in self.root.rglob("*.jsonl"))

    def test_reopen_deny_and_send_reason(self):
        self.launch_ticket()
        self.open_approval()
        self.key("\x1b", "私人管家")
        self.press("\x04")
        self.assertEqual(self.proc.wait(timeout=10), 0)
        self.start()
        self.open_approval()
        self.key("3", "填写拒绝说明")
        self.key("\r", "请填写拒绝说明")
        self.key("\x1b[200~改用已有的本地结果\x1b[201~\r", "已拒绝")
        self.wait_for_receipt()
        self.assertIn("改用已有的本地结果", self.audit())

    def test_timeout_while_desk_is_closed_is_recorded(self):
        self.press("\x04")
        self.assertEqual(self.proc.wait(timeout=10), 0)
        self.env["KIANA_WORK_APPROVAL_TIMEOUT_MS"] = "3500"
        self.start()
        self.launch_ticket()
        self.open_approval()
        self.key("\x1b", "私人管家")
        self.press("\x04")
        self.assertEqual(self.proc.wait(timeout=10), 0)
        row = self.wait_for_receipt()
        self.assertIn("approval expired", self.audit())
        self.assertEqual(row["receipt"]["progress"]["reasonCode"], "approval_expired")
        self.assertIn("审批过期，未及时处理", row["delivery"])

    def test_ticket_permission_is_recorded_per_call(self):
        self.launch_ticket([("bash", {"command": "printf FIRST_CALL"}),
                            ("bash", {"command": "printf SECOND_CALL"})])
        self.assertIn("本次派工都允许", self.open_approval())
        time.sleep(0.45)
        self.press("2")
        time.sleep(0.05)
        self.key("\r", "已允许本次派工")
        row = self.wait_for_receipt()
        self.assertEqual(row["state"], "accepted")
        self.assertGreaterEqual(self.audit().count(f"ticket:{row['id']}:"), 2)

    def test_project_and_desk_consume_only_one_decision(self):
        self.launch_ticket()
        self.open_approval()
        project = Approval()
        project.master, slave = pty.openpty()
        self.addCleanup(os.close, project.master)
        project.size(30, 105)
        project.proc = subprocess.Popen([*self.cli[:2], "--app", "agent"], env=self.env,
                                        cwd=self.site, stdin=slave, stdout=slave, stderr=slave)
        os.close(slave)
        self.addCleanup(project.terminate)
        project.expect("需要你 1")
        project.key("\x1b[200~/approvals\x1b[201~\r", "允许这一次")
        time.sleep(0.45)
        project.press("a")
        time.sleep(0.05)
        project.key("\r", "已允许这一次")
        self.expect("审批已在其他窗口处理或已过期", 4)
        self.assertEqual(self.wait_for_receipt()["state"], "accepted")

    def test_ctrl_d_on_project_approval_card_offers_three_choices(self):
        self.launch_ticket()
        self.open_approval()
        project = Approval()
        project.master, slave = pty.openpty()
        self.addCleanup(os.close, project.master)
        project.size(30, 105)
        env = {**self.env, "KIANA_KEEP_ALIVE": "1",
               "KIANA_TERMINAL_SESSION": "ctrl-d-card", "KIANA_TERMINAL_CHILD": "1"}
        project.proc = subprocess.Popen([*self.cli[:2], "--app", "agent"], env=env,
                                        cwd=self.site, stdin=slave, stdout=slave, stderr=slave)
        os.close(slave)
        self.addCleanup(project.terminate)
        project.expect("需要你 1")
        project.key("\x1b[200~/approvals\x1b[201~\r", "允许这一次")
        project.press("\x04")
        view = project.expect("还有任务在运行")
        self.assertIn("在后台继续", view)
        self.assertIn("取消", view)
        project.press("\x1b")
        project.expect("允许这一次")
        self.assertNotEqual(self.tickets()[0]["state"], "accepted")

    def test_rule_denial_never_offers_an_override(self):
        self.deny = ["command:printf"]
        self.launch_ticket()
        self.wait_for_receipt()
        audit = self.audit()
        self.assertNotIn("approval_requested", audit)
        self.assertNotIn("ticket:" + self.tickets()[0]["id"] + ":", audit)
        self.assertNotEqual(self.tickets()[0]["state"], "accepted")
        self.assertRegex(audit.lower(), r"(?:permission_denied|denied|拒绝|command:printf)")

    def test_sensitive_preview_only_offers_denial(self):
        self.launch_ticket([("bash", {"command": "printf -- '--token' 'FIXTURE_DO_NOT_EXPOSE'"})])
        review = self.expect("拒绝并说明", 8)
        self.assertNotIn("FIXTURE_DO_NOT_EXPOSE", review)
        self.assertNotIn("允许这一次", review)
        self.assertNotIn("本次派工都允许", review)
        self.press("12y")
        self.key("d", "填写拒绝说明")
        self.key("\x1b[200~请不要在参数中包含密钥\x1b[201~\r", "已拒绝")
        self.wait_for_receipt()

    def test_decide_live_command(self):
        self.launch_ticket()
        card = self.open_approval()
        self.assertIn("APPROVED_CMD", card)
        time.sleep(0.45)
        self.press("1")
        time.sleep(0.05)
        self.key("\r", "已允许这一次")
        self.expect("已通过验收", 40)
        self.assertEqual(self.tickets()[0]["state"], "accepted")
        self.assertTrue(any("APPROVED_CMD" in str(m["content"]) for r in self.requests
                            for m in r["messages"] if m["role"] == "tool"))


if __name__ == "__main__":
    unittest.main()
