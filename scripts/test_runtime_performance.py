#!/usr/bin/env python3
"""Measure idle CPU and per-step Kiana overhead after 160 tool calls.

The test drives the real Agent TUI through a POSIX PTY and a loopback-only
streaming model. It is discovered automatically by the `real-binary-scripts` job
and accepts `KIANA_TEST_BIN`; it does not use any external service.
"""

from __future__ import annotations

import fcntl
import json
import os
import pty
import re
import select
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import unittest
from decimal import Decimal
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from statistics import median

STEPS = 160
IDLE_CPU_LIMIT = 2.0
STEP_GROWTH_LIMIT_MS = 20.0


def complete_paint(data: bytes) -> bool:
    return data.rfind(b"\x1b[?2026l") > data.rfind(b"\x1b[?2026h")


def find_binary() -> Path | None:
    explicit = os.environ.get("KIANA_TEST_BIN")
    if explicit:
        path = Path(explicit)
        if not path.is_file():
            raise FileNotFoundError(f"KIANA_TEST_BIN 指向的文件不存在：{path}")
        return path
    repo = Path(__file__).resolve().parents[1]
    target = Path(os.environ.get("CARGO_TARGET_DIR") or repo / "target")
    candidate = target / "debug" / ("kiana.exe" if os.name == "nt" else "kiana")
    return candidate if candidate.is_file() else None


def process_cpu_seconds(pid: int) -> float:
    """Read utime + stime from /proc/<pid>/stat, handling spaces in comm."""
    stat = Path(f"/proc/{pid}/stat").read_text()
    tail = stat[stat.rfind(")") + 2 :].split()
    ticks = int(tail[11]) + int(tail[12])
    return ticks / os.sysconf("SC_CLK_TCK")


class MockModel(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["content-length"])))
        self.server.requests.append(request)
        step = len(self.server.requests)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            if step <= STEPS:
                tool_id = f"read-{step:03d}"
                self.server.tool_ids.append(tool_id)
                self.chunk(
                    {
                        "tool_calls": [
                            dict(
                                index=0,
                                id=tool_id,
                                type="function",
                                function=dict(
                                    name="read",
                                    arguments=json.dumps({"path": f"read-{step:03d}.txt"}),
                                ),
                            )
                        ]
                    },
                    "tool_calls",
                )
            else:
                self.chunk({"content": "PERF_DONE"}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass

    def chunk(self, delta, finish=None):
        chunk = dict(
            id="runtime-performance",
            model="local-test",
            created=0,
            object="chat.completion.chunk",
            choices=[
                dict(
                    index=0,
                    delta={"role": "assistant", **delta},
                    finish_reason=finish,
                )
            ],
            usage=dict(prompt_tokens=11, completion_tokens=2, total_tokens=13),
        )
        self.wfile.write(("data: " + json.dumps(chunk) + "\n\n").encode())
        self.wfile.flush()


def check_step_growth(case: unittest.TestCase, view: str) -> tuple[float, float, Decimal, Decimal]:
    """Check the displayed statistics for a complete 160-step run."""
    first_match = re.search(r"(?:首次|first)\s+([0-9]+(?:\.[0-9]+)?)\s*ms", view)
    latest_match = re.search(r"(?:最新|latest)\s+([0-9]+(?:\.[0-9]+)?)\s*ms", view)
    case.assertIsNotNone(first_match, view)
    case.assertIsNotNone(latest_match, view)
    first = float(first_match.group(1))
    latest = float(latest_match.group(1))
    medians = re.search(
        r"中位数（共\s*(\d+)\s*步）\s*前 20 步\s+([0-9]+\.[0-9]+)\s*ms"
        r"\s*·\s*后 20 步\s+([0-9]+\.[0-9]+)\s*ms",
        view,
    )
    case.assertIsNotNone(medians, view)
    case.assertEqual(int(medians.group(1)), STEPS)
    first_median, last_median = map(Decimal, medians.groups()[1:])
    # One scheduler pause at either endpoint is not a trend. Keep both
    # values in the diagnostics and use disjoint windows for the limit.
    case.assertLessEqual(
        last_median - first_median,
        Decimal(str(STEP_GROWTH_LIMIT_MS)),
        f"后 20 步中位数 {last_median} ms 相对前 20 步 {first_median} ms "
        f"增加超过 {STEP_GROWTH_LIMIT_MS:.0f} ms（首次 {first:.1f} ms，最新 {latest:.1f} ms）",
    )
    return first, latest, first_median, last_median


class StepGrowthTest(unittest.TestCase):
    @staticmethod
    def status(samples: list[Decimal]) -> str:
        return (
            f"首次 {samples[0]:.1f} ms，最新 {samples[-1]:.1f} ms，"
            f"中位数（共 {len(samples)} 步） 前 20 步 {median(samples[:20]):.3f} ms"
            f" · 后 20 步 {median(samples[-20:]):.3f} ms"
        )

    def test_single_last_step_spike_is_still_visible(self):
        samples = [Decimal("34.1")] * (STEPS - 1) + [Decimal("59.0")]
        first, latest, early, late = check_step_growth(self, self.status(samples))
        self.assertEqual((first, latest), (34.1, 59.0))
        self.assertEqual(late - early, 0)

    def test_sustained_growth_fails_even_with_a_slow_first_step(self):
        samples = [Decimal("0.2") * step for step in range(1, STEPS + 1)]
        for first in (samples[0], Decimal("60")):
            with self.subTest(first=first), self.assertRaisesRegex(AssertionError, "中位数"):
                check_step_growth(self, self.status([first, *samples[1:]]))

    def test_exact_limit_and_one_microsecond_over(self):
        early = [Decimal("12.111")] * (STEPS - 20)
        check_step_growth(self, self.status(early + [Decimal("32.111")] * 20))
        with self.assertRaisesRegex(AssertionError, "中位数"):
            check_step_growth(self, self.status(early + [Decimal("32.112")] * 20))

    def test_missing_stats_and_incomplete_run_cannot_pass(self):
        samples = [Decimal("10")] * STEPS
        valid = self.status(samples)
        for view in (
            self.status(samples[:-1]),
            valid.split("中位数")[0],
            valid.split("，", 1)[1],
            valid.replace("最新", "缺失"),
        ):
            with self.subTest(view=view), self.assertRaises(AssertionError):
                check_step_growth(self, view)


@unittest.skipUnless(sys.platform.startswith("linux"), "空闲 CPU 采样依赖 /proc")
class RuntimePerformance(unittest.TestCase):
    def setUp(self):
        binary = find_binary()
        if binary is None:
            self.skipTest("找不到 Kiana 可执行文件：设置 KIANA_TEST_BIN 或先构建 target/debug/kiana")

        profile = tempfile.TemporaryDirectory()
        self.addCleanup(profile.cleanup)
        root = self.root = Path(profile.name)
        agent = root / "agent"
        agent.mkdir(mode=0o700)
        self.project = root / "kiana-project"
        self.project.mkdir()
        for step in range(1, STEPS + 1):
            (self.project / f"read-{step:03d}.txt").write_text("LOCAL_READ_RESULT\n", encoding="utf-8")

        self.server = server = ThreadingHTTPServer(("127.0.0.1", 0), MockModel)
        self.requests = server.requests = []
        self.tool_ids = server.tool_ids = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)

        provider = dict(
            api="openai-completions",
            baseUrl=f"http://127.0.0.1:{server.server_port}/v1",
            apiKey="test-key",
            models=[
                dict(
                    id="local-test",
                    name="Local",
                    input=["text"],
                    contextWindow=200000,
                    maxTokens=4096,
                )
            ],
        )
        (agent / "models.json").write_text(json.dumps({"providers": {"fixture": provider}}))
        (agent / "settings.json").write_text(json.dumps(dict(defaultProvider="fixture", defaultModel="local-test")))
        codex = root / "external"
        codex.write_text('#!/bin/sh\ntouch "$HOME/external-started"\nexit 42\n')
        codex.chmod(0o700)
        self.env = dict(
            PATH=os.environ["PATH"],
            HOME=str(root),
            USERPROFILE=str(root),
            LANG="C.UTF-8",
            KIANA_LANG="zh",
            KIANA_CODING_AGENT_DIR=str(agent),
            KIANA_CONTINUITY_DIR=str(root / "state"),
            KIANA_CODEX_BIN=str(codex),
            TERM="xterm-256color",
            KIANA_OFFLINE="1",
            KIANA_TELEMETRY="0",
            OTEL_SDK_DISABLED="true",
            KIANA_KEEP_ALIVE="0",
        )
        self.master, slave = pty.openpty()
        self.addCleanup(os.close, self.master)
        self.size(36, 120)
        self.proc = subprocess.Popen(
            [binary, "--offline", "--app", "agent"],
            env=self.env,
            cwd=self.project,
            stdin=slave,
            stdout=slave,
            stderr=slave,
            start_new_session=True,
        )
        os.close(slave)
        self.addCleanup(self.terminate)
        self.output = b""
        self.expect("Kiana Agent")

    def size(self, rows, cols):
        fcntl.ioctl(self.master, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

    def terminate(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            self.proc.wait(timeout=10)

    def press(self, data: str):
        os.write(self.master, data.encode())

    def pump(self, timeout: float = 0.1):
        if select.select([self.master], [], [], timeout)[0]:
            try:
                part = os.read(self.master, 65536)
            except OSError:
                return
            self.output += part

    def expect(self, needle: str, timeout: float = 12):
        limit = time.monotonic() + timeout
        data = b""
        while time.monotonic() < limit and self.proc.poll() is None:
            if not select.select([self.master], [], [], 0.1)[0]:
                continue
            try:
                part = os.read(self.master, 65536)
            except OSError:
                break
            self.output += part
            data += part
            if not complete_paint(data):
                continue
            view = re.sub(r"\x1b\[[?0-9;>]*[A-Za-z~]", "", data.decode(errors="replace"))
            if needle in view:
                return view
        self.fail(f"Missing {needle!r} with exit {self.proc.poll()}. {data[-1000:]!r}")

    def rows(self):
        frame = self.output.rsplit(b"\x1b[?2026h", 1)[-1].split(b"\x1b[?2026l", 1)[0]
        chunks = re.split(r"\x1b\[(\d+);1H", frame.decode(errors="replace"))
        rows = {}
        for y, part in zip(chunks[1::2], chunks[2::2]):
            rows.setdefault(int(y), re.sub(r"\x1b\[[?0-9;>]*[A-Za-z~]", "", part))
        return rows

    def snapshot(self):
        return "\n".join(self.rows().values())

    def wait_idle(self, timeout: float = 20):
        limit = time.monotonic() + timeout
        while time.monotonic() < limit:
            self.pump(0.1)
            view = self.snapshot()
            if "描述任务" in view and "Esc 停止" not in view:
                return
        self.fail("界面没有回到空闲状态：" + self.snapshot()[-1000:])

    def send(self, text: str, needle: str, timeout: float = 12):
        self.press("\x1b[200~" + text + "\x1b[201~\r")
        return self.expect(needle, timeout=timeout)

    def quit(self):
        self.press("\x04")
        deadline = time.monotonic() + 10
        while self.proc.poll() is None and time.monotonic() < deadline:
            self.pump(0.05)
        self.assertEqual(self.proc.wait(timeout=2), 0)
        self.assertFalse((self.root / "external-started").exists())
        self.assertNotIn(b"test-key", self.output)

    def test_idle_cpu_and_per_step_overhead_after_160_tool_calls(self):
        self.send("连续读取 160 个文件", "PERF_DONE", timeout=180)
        self.wait_idle()
        self.assertEqual(len(self.requests), STEPS + 1)
        self.assertEqual(len(self.tool_ids), STEPS)
        self.assertEqual(len(set(self.tool_ids)), STEPS)

        start_cpu = process_cpu_seconds(self.proc.pid)
        start = time.monotonic()
        while time.monotonic() - start < 2.5:
            self.pump(0.05)
        elapsed = time.monotonic() - start
        idle_cpu = (process_cpu_seconds(self.proc.pid) - start_cpu) / elapsed * 100.0
        self.assertLess(
            idle_cpu,
            IDLE_CPU_LIMIT,
            f"空闲 2.5 秒窗口的进程 CPU 为 {idle_cpu:.2f}%",
        )

        view = self.send("/status", "空闲 CPU")
        self.assertIn("Kiana 自身耗时", view)
        self.assertIn("空闲 CPU", view)
        self.assertRegex(view, rf"工具调用\s*{STEPS}\s*次")

        idle_match = re.search(r"空闲 CPU\s+([0-9]+(?:\.[0-9]+)?)%", view)
        self.assertIsNotNone(idle_match, view)
        status_idle = float(idle_match.group(1))
        self.assertLess(
            status_idle,
            IDLE_CPU_LIMIT,
            f"/status 显示的空闲 CPU 为 {status_idle:.1f}%",
        )

        first, latest, first_median, last_median = check_step_growth(self, view)
        print(
            f"{STEPS} 步自身耗时：首次 {first:.1f} ms，最新 {latest:.1f} ms，"
            f"前 20 步中位数 {first_median} ms，后 20 步中位数 {last_median} ms，"
            f"中位数增幅 {last_median - first_median} ms，"
            f"空闲 CPU 进程 {idle_cpu:.2f}%，/status {status_idle:.1f}%",
            flush=True,
        )
        self.quit()


if __name__ == "__main__":
    unittest.main()
