#!/usr/bin/env python3
"""Exercise the local file boundary and actual prompt through the PTY."""
import json
import subprocess
import unittest

import test_agent_tui as agent
from test_terminal_mouse import Mouse


class Diagnostic(agent.Model):
    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(req)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if req["messages"][-1]["role"] == "tool":
            self.chunk({"content": "诊断已结束"}, "stop")
        else:
            self.tool("bash", dict(command="printf 'src/x.rs:15:3: diagnostic'"))
        self.wfile.write(b"data: [DONE]\n\n")


class Files(Mouse):
    def launch_agent(self):
        folder = self.project / "src"
        folder.mkdir()
        self.path = folder / "x.rs"
        self.path.write_text("".join(f"fn line_{i:02}() {{}}\n" for i in range(1, 42)))
        if self._testMethodName == "test_narrow":
            self.width = 56
        if self._testMethodName == "test_tool_location":
            self.server.RequestHandlerClass = Diagnostic
        if self._testMethodName == "test_diff":
            self.git("init", "-q")
            self.git("add", ".")
            self.git("-c", "user.email=local@example.org", "-c", "user.name=local",
                     "commit", "-q", "-m", "initial")
            self.path.write_text(self.path.read_text().replace("line_14", "after_change"))
        if self._testMethodName in {"test_ignored", "test_outside", "test_binary", "test_long"}:
            if self._testMethodName == "test_outside":
                outside = self.root / "outside"
                outside.write_text("OUTSIDE_SENTINEL")
                self.path.unlink()
                self.path.symlink_to(outside)
            elif self._testMethodName == "test_ignored":
                (self.project / ".gitignore").write_text("src/x.rs\n")
            elif self._testMethodName == "test_binary":
                self.path.write_bytes(b"\x00HIDDEN_BINARY")
            else:
                self.path.write_text("text\n"*2100+"LONG_TAIL\n")
        super().launch_agent()

    def git(self, *args):
        subprocess.run(["git", *args], check=True, cwd=self.project, env=self.env, capture_output=True)

    def browse(self):
        self.key("\x14", "项目文件")
        self.point("src/", "x.rs")

    def preview(self, needle):
        self.browse()
        if needle not in "".join(self.rows().values()):
            self.expect(needle)

    def select(self):
        self.preview("只读预览")
        self.assertIn("line_01", "".join(self.rows().values()))
        self.key("\t", "第 1–1 行")
        self.key("\x1b[B"*9, "第 10–10 行")
        self.key("\x1b[1;2B"*10, "第 10–20 行")
        self.key("\r", "@src/x.rs:10-20")
        self.assertFalse(self.requests)

    def test_selected_lines_only(self):
        self.select()
        self.key("\r", "确认完成")
        body = json.dumps(self.requests[-1]["messages"][-1], ensure_ascii=False)
        self.assertIn("@src/x.rs:10-20", body)
        for line in range(1, 42):
            self.assertEqual(f"line_{line:02}" in body, 10 <= line <= 20)
        self.quit()

    def test_stale(self):
        self.select()
        self.path.write_text(self.path.read_text().replace("line_14", "CHANGED"))
        self.key("\r", "所选内容已变化")
        self.assertFalse(self.requests)
        self.key("\x03", "描述任务")
        self.quit()

    def test_typing_a_location_is_plain_text(self):
        self.send("错误在 @src/x.rs:10-20", "确认完成")
        self.assertNotIn("line_10", json.dumps(self.requests[0]))
        self.quit()

    def test_change_ignore_before_sending(self):
        self.select()
        (self.project / ".gitignore").write_text("src/x.rs\n")
        self.key("\r", "已被忽略")
        self.assertFalse(self.requests)
        self.key("\x03", "描述任务")
        self.quit()

    def test_binary(self):
        self.preview("二进制文件不预览")
        self.assertNotIn(b"HIDDEN_BINARY", self.output)
        self.key("\x1b", "描述任务")
        self.quit()

    def test_ignored(self):
        self.preview("已被忽略")
        self.assertNotIn(b"line_01", self.output)
        self.key("\x1b", "描述任务")
        self.quit()

    def test_outside(self):
        self.preview("已被忽略")
        self.assertNotIn(b"OUTSIDE_SENTINEL", self.output)
        self.key("\x1b", "描述任务")
        self.quit()

    def test_long(self):
        self.preview("仅显示开头")
        self.key("\t", "第 1–1 行")
        self.key("\x1b[F", "第 2000–2000 行")
        self.assertNotIn(b"LONG_TAIL", self.output)
        self.key("\x1b", "描述任务")
        self.quit()

    def test_narrow(self):
        self.browse()
        self.assertNotIn(b"line_01", self.output)
        self.key("\t", "line_01")
        self.key("\t", "项目文件")
        self.key("\x1b", "描述任务")
        self.quit()

    def test_diff(self):
        self.send("/diff", "after_change")
        self.key("\r", "只读预览")
        self.assertIn("after_change", "".join(self.rows().values()))
        self.key("\x1b", "Git 改动")
        self.point("diff --git", "只读预览")
        self.assertFalse(self.requests)
        self.key("\x1b", "Git 改动")
        self.key("\x1b", "描述任务")
        self.quit()

    def test_tool_location(self):
        self.send("诊断", "诊断已结束")
        self.key("\x1b[1;5A"*2, "src/x.rs")
        self.key("\r", "第 15–15 行")
        self.assertIn("line_15", "".join(self.rows().values()))
        self.key("\x1b", "诊断已结束")
        self.quit()


class Trust(agent.ProjectTrust):
    def test_untrusted_project_has_no_preview(self):
        self.key("\x1b[B"*2+"\r", "Kiana Agent")
        self.key("\x14", "项目文件")
        self.key("README", "项目未信任")
        self.assertNotIn(b"LOCAL_READ_RESULT", self.output)
        self.key("\x1b", "描述任务")
        self.quit()


if __name__ == "__main__":
    unittest.main()
