#!/usr/bin/env python3
"""Drive scoped local memory review via the real keyboard and mouse handlers."""
import json
import time
import unittest

from test_terminal_mouse import Mouse
from test_work_team_tui import drain_pty

DOWN = "\x1b[B"
ESC = "\x1b"
PRIVATE = "私有条件-ALPHA-3425"
MISSING = "miss-ZULU-7531"


def topic(root, key, title, body, parent=None):
    path = root / "topics" / (key + ".md")
    path.parent.mkdir(parents=True, exist_ok=True)
    derived = f'derived_from: ["{parent}"]\n' if parent else ""
    path.write_text(f'---\nid: {key}\nname: "{title}"\ndescription: "约定"\ntype: user\n'
                    f'revision: 1\n{derived}---\n{body}')
    return path


class Review(Mouse):
    args = ["--app", "agent", "--trust-project", "--permission-mode", "default"]

    def launch_agent(self):
        self.local = self.project / "project-notes"
        self.personal = self.root / "personal-notes"
        self.original = topic(self.local, "style", "代码格式", PRIVATE)
        self.child = topic(self.local, "style-copy", "派生的约定", PRIVATE, "style")
        self.other = topic(self.personal, "style", "代码格式", "PERSONAL-ONLY")
        settings = self.root / "agent" / "settings.json"
        config = json.loads(settings.read_text())
        config["memory"] = {"enabled": True, "autoExtract": False, "root": str(self.local),
                            "userRoot": str(self.personal), "scopes": {"user": True}}
        settings.write_text(json.dumps(config))
        super().launch_agent()

    def finish_local(self):
        self.quit()
        self.assertFalse(self.requests)
        for path in self.root.rglob("*"):
            if not path.is_file() or path.is_symlink() or path in (self.original, self.child, self.other):
                continue
            data = path.read_bytes()
            for text in (PRIVATE, MISSING):
                self.assertNotIn(text.encode(), data, str(path))

    def open_results(self):
        self.send("/memory check", "先选择一个范围")
        self.point("项目记忆", "输入隐藏")
        self.send(PRIVATE, "匹配条目")
        self.assertNotIn(PRIVATE.encode(), self.output)
        self.assertNotIn(b"PERSONAL-ONLY", self.output)
        self.assertIn("只查了所选本地记忆", "\n".join(self.rows().values()))

    def test_scope_and_masked_negative_query_stay_local(self):
        before = {p: p.read_bytes() for p in [self.original, self.child, self.other]}
        self.send("/memory check", "先选择一个范围")
        self.key(DOWN + "\r", "个人记忆  ·  区分大小写")
        self.key("\x1b[200~" + PRIVATE + "\x1b[201~", "••••")
        self.key(ESC, "描述任务")
        self.send("/memory check", "先选择一个范围")
        self.key("\r", "输入隐藏")
        self.send(MISSING, "没有字面匹配")
        self.key(ESC, "描述任务")
        self.assertFalse(any(text.encode() in self.output for text in [PRIVATE, MISSING]))
        self.assertEqual(before, {p: p.read_bytes() for p in before})
        self.finish_local()

    def test_click_to_review_and_confirm_cascades_in_just_one_scope(self):
        self.open_results()
        self.point("代码格式", PRIVATE)
        self.point("忘记此条", "确认忘记这条记忆")
        self.key("\r", "匹配条目")
        self.assertTrue(self.original.exists())
        self.key("\r", "查看记忆")
        self.key(DOWN + "\r", "确认忘记这条记忆")
        self.key(DOWN + "\r", "项目记忆已忘记 2 条")
        self.assertFalse(self.original.exists() or self.child.exists())
        self.assertTrue(self.other.is_file())
        self.key("\r", "先选择一个范围")
        self.point("个人记忆", "输入隐藏")
        self.send("代码格式", "匹配条目")
        self.assertNotIn(b"PERSONAL-ONLY", self.output)
        self.point("代码格式", "PERSONAL-ONLY")
        self.key(ESC, "描述任务")
        self.finish_local()

    def test_edit_during_confirmation_cannot_be_deleted(self):
        self.open_results()
        self.key("\r", PRIVATE)
        self.key(DOWN + "\r", "确认忘记这条记忆")
        topic(self.local, "style", "代码格式", "NEW-CONTENT")
        self.key(DOWN + "\r", "已更改或移除")
        self.assertIn("NEW-CONTENT", self.original.read_text())
        self.assertTrue(self.child.exists())
        self.key(ESC, "描述任务")
        self.finish_local()


class Remember(Mouse):
    """Only a message that is nothing but "remember this" may stay away from the model."""

    args = ["--app", "agent", "--trust-project", "--permission-mode", "default"]

    def turns(self):
        """Requests that answer the user. Picking relevant memories asks the model without tools."""
        return [request for request in self.requests if request.get("tools")]

    def ask(self, text, needle, sent):
        """Type one message and check how many answers the model was asked for."""
        before = len(self.turns())
        self.send(text, needle)
        limit = time.monotonic() + 8
        while time.monotonic() < limit and (
            len(self.turns()) - before < sent or "Enter 发送" not in "".join(self.rows().values())
        ):
            self.output += drain_pty(self.master, lambda: False, time.monotonic() + 0.1)
        self.output += drain_pty(self.master, lambda: False, time.monotonic() + 0.5)
        self.assertEqual(len(self.turns()) - before, sent, text)
        if sent:
            self.assertIn(text, json.dumps(self.turns()[-1]["messages"], ensure_ascii=False))

    def saved(self):
        return "\n".join(p.read_text() for p in self.root.rglob("topics/*.md"))

    def test_only_a_pure_request_to_remember_skips_the_model(self):
        self.ask("把 check.py 的报错修好，修完不要再改别的文件", "本地回复", 1)
        self.ask("登录页每次都要点两下才能进，帮我查查", "本地回复", 1)
        self.assertEqual(self.saved(), "")

        self.ask("记住：提交信息写英文", "已记住：提交信息写英文", 0)
        self.assertIn("提交信息写英文", self.saved())

        # A standing rule is saved with its "never again" and still reaches the model.
        self.ask("别再往 main 分支推代码", "已记住：别再往 main 分支推代码", 1)
        self.assertIn("别再往 main 分支推代码", self.saved())
        self.assertIn("already in memory", json.dumps(self.turns()[-1]["messages"]))
        self.quit()


if __name__ == "__main__":
    unittest.main()
