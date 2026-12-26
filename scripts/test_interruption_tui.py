"""Kill only our fixture Kiana worker and reopen the real UI against a local provider."""
from __future__ import annotations

import json
import os
import re
import select
import time
import unittest

from test_agent_tui import Model, Terminal

CSI_RE = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]")
OSC_RE = re.compile(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")
FRAME_STARTS = (b"\x1b[?2026h", b"\x1b[H")


class CompletedCommandModel(Model):
    command_text = "printf 'one\\n' >> completed.txt"

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        messages = request["messages"]
        last = str(messages[-1])
        try:
            if len(self.server.requests) == 2:
                # The first tool outcome is already in the transcript when this
                # second provider call starts. Leave that call unresolved.
                self.chunk({"content": "已收到第一次命令结果"})
                self.server.release.wait(timeout=20)
            elif messages[-1]["role"] == "tool" and "Verify the current result" in last:
                self.chunk({"content": "已核对，未重复运行"}, "stop")
            else:
                self.tool("bash", {"command": self.command_text})
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass


class LongBashModel(Model):
    command_text = "touch started.marker && exec sleep 30"

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            self.tool("bash", {"command": self.command_text})
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError):
            pass


class Interrupted(Terminal):
    args = ["--app", "agent", "--permission-mode", "default"]

    def current_frame(self):
        """Decode only the most recent synchronized paint block on screen."""
        pos = -1
        for marker in FRAME_STARTS:
            pos = max(pos, self.output.rfind(marker))
        chunk = self.output[pos:] if pos >= 0 else self.output
        text = chunk.decode(errors="replace")
        return CSI_RE.sub("", OSC_RE.sub("", text))

    def pump(self, timeout=0.05):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if not select.select([self.master], [], [], 0.02)[0]:
                continue
            try:
                part = os.read(self.master, 65536)
            except OSError:
                return
            if not part:
                return
            self.output += part

    def wait_frame(self, needles, timeout=3.0, absent=()):
        limit = time.monotonic() + timeout
        while time.monotonic() < limit and self.proc.poll() is None:
            self.pump(0.03)
            frame = self.current_frame()
            if all(n in frame for n in needles) and not any(n in frame for n in absent):
                return frame
        self.fail(
            f"current_frame missing {needles} (absent={absent}, exit={self.proc.poll()}): "
            f"{self.current_frame()[-1500:]!r}"
        )

    def kill_hard(self):
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait(timeout=6)
        self.assertLess(self.proc.returncode, 0)

    def launch_continue(self):
        self.args = [*Interrupted.args, "--continue"]
        before = time.monotonic()
        self.launch_agent()
        return before

    def reopen(self, marker="SLOW_TURN", *, expect=True):
        self.kill_hard()
        count = len(self.requests)
        before = self.launch_continue()
        elapsed = 0.0
        if expect:
            elapsed = self.wait_recovery(before, marker)
        self.pump(0.12)
        self.assertEqual(len(self.requests), count, "opening history must not call a model")
        return elapsed

    def wait_recovery(self, before, marker=None, extra=()):
        needles = list(extra) if extra else ["上次在这里中断"]
        if marker:
            needles.append(marker)
        self.wait_frame(needles, timeout=5.0)
        elapsed = time.monotonic() - before
        self.assertLess(elapsed, 1.0, f"recovery frame took {elapsed:.3f}s")
        print(f"reopen={elapsed:.3f}s", flush=True)
        return elapsed

    def view(self):
        return CSI_RE.sub("", self.output.decode(errors="replace"))

    def session_files(self):
        return sorted(p for p in self.root.rglob("*.jsonl") if p.is_file())

    def jsonl_bytes(self):
        return {p: p.read_bytes() for p in self.session_files()}

    def project_snapshot(self):
        return {
            str(p.relative_to(self.project)): p.read_bytes()
            for p in self.project.rglob("*")
            if p.is_file()
        }

    def stable_jsonl(self):
        last = self.jsonl_bytes()
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            self.pump(0.2)
            now = self.jsonl_bytes()
            if now == last and now:
                return now
            last = now
        self.fail("session jsonl never settled to a stable baseline")

    def set_resume_enabled(self):
        settings = self.root / "agent" / "settings.json"
        config = json.loads(settings.read_text())
        config.setdefault("ui", {})["resumeInterrupted"] = True
        settings.write_text(json.dumps(config))

    def auto_entries(self):
        count = 0
        for data in self.jsonl_bytes().values():
            for line in data.decode(errors="replace").splitlines():
                try:
                    entry = json.loads(line)
                except ValueError:
                    continue
                if entry.get("customType") == "kiana.interruption-auto":
                    count += 1
        return count

    def agent_scope_entries(self, added):
        """Accept only the isolated Agent focus marker written by `--app agent`."""
        if not added.endswith(b"\n"):
            return None
        entries = []
        for line in added.splitlines():
            try:
                entry = json.loads(line)
            except ValueError:
                return None
            data = entry.get("data") if isinstance(entry, dict) else None
            if (
                not isinstance(entry, dict)
                or entry.get("type") != "custom"
                or entry.get("customType") != "kiana.work.focus"
                or data
                != {
                    "workId": None,
                    "engineFocus": True,
                    "productScope": True,
                    "isolatedChat": True,
                }
                or not isinstance(entry.get("id"), str)
                or not entry["id"]
                or not isinstance(entry.get("timestamp"), str)
                or not entry["timestamp"]
            ):
                return None
            entries.append(entry)
        return entries

    def partial_files(self):
        return list(self.root.rglob("*.jsonl.partial"))

    def draft_lines(self, frame):
        return [line for line in frame.splitlines() if "›" in line]

    # --- 原有测试 ---

    def test_prompt_is_a_choice_and_dismissal_survives_reopening(self):
        self.send("SLOW_TURN", "正在等待第二段")
        self.reopen()
        frame = self.current_frame()
        self.assertIn("SLOW_TURN", frame)
        self.assertIn("重新来", frame)
        self.server.release.set()
        self.send("/recover discard", "已停止之前的任务")
        dismissed = [
            json.loads(line)
            for data in self.jsonl_bytes().values()
            for line in data.decode().splitlines()
            if '"kiana.interruption-dismissed"' in line
        ]
        self.assertTrue(dismissed)
        for entry in dismissed:
            self.assertIsInstance(entry["data"], str)

        self.reopen(expect=False)
        self.wait_frame(["已停止之前的任务，保留原记录和文件。"], timeout=5.0)
        self.assertNotIn("上次在这里中断", self.current_frame())
        self.assertEqual(len(self.requests), 1)
        self.quit()

    def test_explicit_continue_can_still_request_approval(self):
        self.send("DELAY_WRITE", "正在核对写入")
        self.reopen(marker="DELAY_WRITE")
        self.assertFalse((self.project / "delayed.txt").exists())
        self.server.release.set()
        self.send("/recover continue", "MUST_NOT_BE_WRITTEN")
        self.assertFalse((self.project / "delayed.txt").exists())
        self.approve("1", "已收到工具结果")
        self.assertEqual((self.project / "delayed.txt").read_text(), "MUST_NOT_BE_WRITTEN")
        self.assertEqual(len(self.requests), 3)
        self.quit()

    def test_pending_approval_never_becomes_permission(self):
        self.send("CHECK_WRITE", "APPROVAL_SENTINEL")
        self.reopen(marker="CHECK_WRITE")
        self.assertIn("未执行", self.current_frame())
        self.assertFalse((self.project / "approval.txt").exists())
        self.send("/recover continue", "已收到工具结果")
        self.assertEqual(len(self.requests), 2)
        self.assertFalse((self.project / "approval.txt").exists())
        self.quit()

    def test_restart_only_edits_a_draft(self):
        self.send("SLOW_TURN", "正在等待第二段")
        self.reopen()
        self.send("/recover restart", "已取回原问题")
        self.assertIn("SLOW_TURN", self.view())
        self.assertEqual(len(self.requests), 1)
        self.key("\x03", "描述任务")
        self.quit()

    def test_completed_command_is_not_dispatched_again(self):
        self.server.RequestHandlerClass = CompletedCommandModel
        self.send("执行一次本地命令", "请求运行命令")
        self.approve("1", "已收到第一次命令结果")
        result = self.project / "completed.txt"
        self.assertEqual(result.read_text(), "one\n")
        self.reopen(marker="执行一次本地命令")
        self.assertIn("已有成功回执", self.current_frame())
        self.server.release.set()
        self.send("/recover continue", "已核对，未重复运行")
        self.assertEqual(result.read_text(), "one\n")
        self.assertEqual(len(self.requests), 4)
        self.quit()

    def test_user_opt_in_waits_for_the_first_frame(self):
        self.send("SLOW_TURN", "正在等待第二段")
        self.set_resume_enabled()
        self.reopen()
        self.server.release.set()
        self.expect("第二段到达", 8)
        self.assertEqual(len(self.requests), 2)
        self.quit()

    # --- A13: restart 草稿跨重开持久化且绝不自动回车 ---

    def test_restart_draft_survives_reopen_and_waits_for_enter(self):
        self.send("SLOW_TURN", "正在等待第二段")
        self.reopen()
        self.send("/recover restart", "已取回原问题，请核对已完成的操作再发送。")
        self.assertTrue(any("SLOW_TURN" in l for l in self.draft_lines(self.current_frame())))
        self.assertNotIn("上次在这里中断", self.current_frame())
        self.assertEqual(len(self.requests), 1)

        self.kill_hard()
        before = self.launch_continue()
        self.wait_frame(["SLOW_TURN", "已取回原问题"], timeout=5.0, absent=["上次在这里中断"])
        self.assertLess(time.monotonic() - before, 1.0)
        self.assertTrue(any("SLOW_TURN" in l for l in self.draft_lines(self.current_frame())))
        deadline = time.monotonic() + 2.5
        while time.monotonic() < deadline:
            self.pump(0.1)
        self.assertEqual(len(self.requests), 1, "restart draft must never auto-send")

        # 手动按 Enter 后草稿真正发出，模型请求 +1。
        self.press("\r")
        self.server.release.set()
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and len(self.requests) < 2:
            self.pump(0.05)
        self.assertEqual(len(self.requests), 2)
        self.expect("第二段到达", 8)

        # 预填后改发别的用户消息并完成后重开，不再预填旧 restart 草稿。
        self.send("SLOW_TURN second", "正在等待第二段")
        self.reopen(marker="SLOW_TURN second")
        self.send("/recover restart", "已取回原问题")
        self.server.release.set()
        self.key("\x03", "描述任务")
        self.send("别的指令", "本地回复")
        self.quit()
        self.args = [*Interrupted.args, "--continue"]
        self.launch_agent()
        self.wait_frame(["别的指令"], timeout=5.0, absent=["已取回原问题"])
        self.assertFalse(any("SLOW_TURN" in l for l in self.draft_lines(self.current_frame())))

    # --- A3 / A4: 三阶段各 10 次 kill -9 重开 ---

    def assert_ten_reopens_clean(self, user_marker, ui_markers, extra_check=None):
        session_base = self.stable_jsonl()
        files_base = self.project_snapshot()
        reqs0 = len(self.requests)
        for turn in range(10):
            self.kill_hard()
            before = self.launch_continue()
            elapsed = self.wait_recovery(before, None, extra=[*ui_markers, user_marker])
            self.assertLess(elapsed, 1.0)
            self.pump(0.08)
            self.assertEqual(len(self.requests), reqs0, f"turn {turn}: model called on open")
            now = self.jsonl_bytes()
            self.assertEqual(set(now), set(session_base), f"turn {turn}: jsonl files changed")
            added = 0
            for path, data in now.items():
                base = session_base[path]
                if data == base:
                    continue
                self.assertTrue(
                    data.startswith(base), f"turn {turn}: existing jsonl changed"
                )
                # `--app agent` records its isolated Agent scope on every launch
                # (work_engine.rs::switch_to_agents). Nothing else may be appended.
                scope = self.agent_scope_entries(data[len(base):])
                self.assertIsNotNone(scope, f"turn {turn}: unexpected jsonl append")
                added += len(scope)
            self.assertEqual(
                added, turn + 1, f"turn {turn}: unexpected jsonl append count"
            )
            self.assertEqual(self.project_snapshot(), files_base, f"turn {turn}: project files changed")
            self.assertFalse((self.project / "approval.txt").exists())
            self.assertFalse((self.project / "running.txt").exists())
            if extra_check is not None:
                extra_check(turn)

    def test_ten_kills_during_streaming_text(self):
        self.send("SLOW_TURN", "正在等待第二段")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            self.pump(0.05)
            if any("正在等待第二段" in p.read_text(errors="replace") for p in self.partial_files()):
                break
        self.assertTrue(self.partial_files(), "expected a .partial sidecar before kill")
        canonical = b"".join(self.jsonl_bytes().values()).decode(errors="replace")
        self.assertNotIn("正在等待第二段", canonical)

        def check_partial(_turn):
            if "中断前已收到的内容（未落盘）" not in self.current_frame():
                self.send("/recover", "中断前已收到的内容（未落盘）")
            frame = self.current_frame()
            self.assertIn("中断前已收到的内容（未落盘）", frame)
            self.assertIn("正在等待第二段", frame)
            canonical_now = b"".join(self.jsonl_bytes().values()).decode(errors="replace")
            self.assertNotIn("正在等待第二段", canonical_now)

        self.assert_ten_reopens_clean("SLOW_TURN", ["上次在这里中断"], check_partial)
        partials = self.partial_files()
        self.assertTrue(partials)
        self.send("/recover discard", "已停止之前的任务")
        deadline = time.monotonic() + 2
        while time.monotonic() < deadline and any(p.exists() for p in partials):
            self.pump(0.05)
        for path in partials:
            self.assertFalse(path.exists(), f"{path} still exists after discard")
        self.quit()

    def test_ten_kills_during_foreground_command(self):
        self.server.RequestHandlerClass = LongBashModel
        self.send("FOREGROUND_BASH 执行长命令", "仅允许这一次")
        self.approve("1", "运行  touch started.marker")
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and not (self.project / "started.marker").exists():
            self.pump(0.05)
        self.assertTrue((self.project / "started.marker").exists(), "bash never started")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            self.pump(0.05)
            if any(b"kiana.tool-dispatch" in data for data in self.jsonl_bytes().values()):
                break
        self.assertTrue(any(b"kiana.tool-dispatch" in d for d in self.jsonl_bytes().values()))

        def check_running(_turn):
            self.assertIn("结果未知，请核对", self.current_frame())

        self.assert_ten_reopens_clean("FOREGROUND_BASH", ["上次在这里中断"], check_running)
        self.send("/recover discard", "已停止之前的任务")
        self.quit()

    def test_ten_kills_during_approval_wait(self):
        self.send("CHECK_WRITE", "仅允许这一次")
        self.assertFalse((self.project / "approval.txt").exists())

        def check_waiting(_turn):
            self.assertIn("未执行", self.current_frame())

        self.assert_ten_reopens_clean(
            "CHECK_WRITE", ["上次在这里中断", "未执行"], check_waiting
        )
        self.send("/recover discard", "已停止之前的任务")
        self.assertFalse((self.project / "approval.txt").exists())
        self.quit()

    # --- A10 / A11 / A12: 自动继续默认关、预算 2 次封顶、按键取消 ---

    def test_auto_resume_default_off_never_sends(self):
        self.send("SLOW_TURN", "正在等待第二段")
        self.reopen()
        frame = self.current_frame()
        self.assertIn("上次在这里中断", frame)
        self.assertTrue(frame.strip(), "first frame must not be blank")
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            self.pump(0.1)
        self.assertEqual(len(self.requests), 1)
        self.assertIn("上次在这里中断", self.current_frame())
        self.quit()

    def test_auto_resume_budget_allows_only_two_auto_continues(self):
        self.set_resume_enabled()
        self.send("SLOW_TURN", "正在等待第二段")
        self.reopen(expect=False)

        # 第 1、2 次重开各自动续接 1 次，在第一段流式文本出现后立即 kill -9（assistant 未落盘）。
        for expected_reqs, expected_auto in [(2, 1), (3, 2)]:
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline and len(self.requests) < expected_reqs:
                self.pump(0.05)
            self.assertEqual(len(self.requests), expected_reqs)
            self.wait_frame(["正在等待第二段"], timeout=5.0)
            self.assertEqual(self.auto_entries(), expected_auto)
            self.kill_hard()
            self.args = [*Interrupted.args, "--continue"]
            self.launch_agent()

        # 第 3 次重开预算耗尽：恢复卡仍显示，>3s 内不自动发请求；手动 continue 仍可执行。
        before = time.monotonic()
        self.wait_frame(["上次在这里中断"], timeout=5.0)
        self.assertLess(time.monotonic() - before, 1.0)
        deadline = time.monotonic() + 3.2
        while time.monotonic() < deadline:
            self.pump(0.1)
        self.assertEqual(len(self.requests), 3, "third reopen must not auto-continue")
        self.assertIn("上次在这里中断", self.current_frame())

        self.server.release.set()
        self.send("/recover continue", "正在等待第二段")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and len(self.requests) < 4:
            self.pump(0.05)
        self.assertEqual(len(self.requests), 4)
        self.expect("第二段到达", 8)
        self.quit()

    def test_auto_resume_key_press_cancels_countdown(self):
        self.set_resume_enabled()
        self.send("SLOW_TURN", "正在等待第二段")
        self.reopen()
        self.press("x")
        self.wait_frame(["› x"], timeout=2.0)
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            self.pump(0.1)
        self.assertEqual(len(self.requests), 1)
        self.assertIn("上次在这里中断", self.current_frame())
        self.key("\x03", "描述任务")
        self.quit()


if __name__ == "__main__":
    unittest.main()
