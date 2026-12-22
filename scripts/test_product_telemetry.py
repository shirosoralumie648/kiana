#!/usr/bin/env python3
"""Drive product settings, consent and the local queue against loopback only."""
import json
import os
import pty
import re
import select
import subprocess
import threading
import time
import tomllib
import unittest
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import test_agent_tui as agent


class Collector(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.send_response(404)
        self.end_headers()

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if self.path == "/v1/telemetry/product":
            self.server.batches.append((dict(self.headers), body))
            self.send_response(self.server.status)
            self.end_headers()
            return
        if self.path == "/api/auth/device/start":
            reply = dict(device_code="p" * 43, user_code="KIAN-123456", expires_in=90, interval=1)
        elif self.path == "/api/auth/device/poll":
            device = str(uuid.uuid4())
            reply = dict(access_token="kds1." + device + "." + "a" * 43, token_type="Bearer",
                         session_id=device, account_id=str(uuid.uuid4()), expires_in=300)
        else:
            return self.do_GET()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(reply).encode())


class Profile(agent.Terminal):
    def start(self):
        self.home = self.root / "agent"
        self.cli[1] = "--no-mcp"
        for key in ("KIANA_TELEMETRY", "KIANA_OFFLINE", "OTEL_SDK_DISABLED"):
            self.env.pop(key)
        self.worker = ThreadingHTTPServer(("127.0.0.1", 0), Collector)
        threading.Thread(target=self.worker.serve_forever, daemon=True).start()
        self.addCleanup(self.worker.server_close)
        self.addCleanup(self.worker.shutdown)
        self.worker.status = 204
        self.worker.batches = []
        self.env["KIANA_API_BASE_URL"] = f"http://127.0.0.1:{self.worker.server_port}"

    def command(self, *args, **extra):
        result = subprocess.run([self.cli[0], *args], cwd=self.root, env=dict(self.env, **extra),
                                stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=20)
        self.assertEqual(result.returncode, 0, result.stderr[-500:])
        return result.stdout

    def show(self):
        return json.loads(self.command("telemetry", "show"))

    def toggle(self, enabled):
        self.command("config", "set", "telemetry.product", "true" if enabled else "false")

    def login(self, answer):
        fd, slave = pty.openpty()
        proc = subprocess.Popen([self.cli[0], "login", "--device-code"], env=self.env,
                                cwd=self.root, stdin=slave, stdout=slave, stderr=slave)
        os.close(slave)
        sent, output = False, b""
        deadline = time.monotonic() + 10
        try:
            while proc.poll() is None and time.monotonic() < deadline:
                if not select.select([fd], [], [], .1)[0]:
                    continue
                try:
                    data = os.read(fd, 8192)
                except OSError:
                    break
                if not data:
                    break
                output += data
                if "是否发送匿名使用数据".encode() in output and not sent:
                    os.write(fd, (answer + "\r").encode())
                    sent = True
            self.assertEqual(proc.wait(timeout=2), 0, output[-250:])
            return sent
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            os.close(fd)

    def test_first_cloud_login_asks_once_and_empty_answer_defaults_to_off(self):
        self.assertTrue(self.login(""))
        self.assertIs(json.loads((self.home / "settings.json").read_text())["telemetry"]["product"], False)
        self.assertFalse(self.login("y"))
        self.assertEqual(self.show(), [])
        self.assertEqual(self.worker.batches, [])

    def test_first_cloud_login_yes_queues_only_the_install_event(self):
        self.assertTrue(self.login("y"))
        self.assertEqual([e["event"] for e in self.show()], ["install"])
        self.assertFalse(self.login("n"))
        self.assertTrue(json.loads((self.home / "settings.json").read_text())["telemetry"]["product"])

    def wait_for_turn(self, turns):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            events = self.show()
            if sum(e.get("command") == "chat" for e in events) >= turns:
                return
            time.sleep(0.1)
        self.fail(f"missing settled turn {turns} in {events!r}")

    def test_settings_and_queue_privacy_with_real_tool_call(self):
        self.worker.status = 503
        super().start()
        self.send("/settings", "模型 · 默认模型")
        self.key("\x1b[A", "隐私 · 匿名使用数据")
        self.key("\x1b", "描述任务")
        self.send("/settings telemetry.product true", "已开启")
        self.send("SHOW_TOOL SECRET_PROMPT", "已收到工具结果")
        self.wait_for_turn(1)
        self.send("SECOND_ROUND", "已收到工具结果")
        self.wait_for_turn(2)
        self.quit()
        events = self.show()
        names = [e["event"] for e in events]
        for name in ("install", "first_turn", "command", "session", "tool", "provider"):
            self.assertIn(name, names)
        self.assertEqual(names.count("first_turn"), 1)
        self.assertEqual(next(e for e in events if e["event"] == "session")["turns"], 2)
        self.assertEqual(len(self.worker.batches), 1)
        headers, payload = self.worker.batches[0]
        # Schema 2 adds the public release number. Every other build reports "other".
        version = tomllib.loads((Path(__file__).resolve().parents[1] / "Cargo.toml").read_text())["workspace"]["package"]["version"]
        release = version if re.fullmatch(r"\d+\.\d+\.\d+", version) else "other"
        self.assertEqual(payload, {"version": 2, "release": release, "events": events})
        self.assertTrue({"authorization", "cookie"}.isdisjoint(k.lower() for k in headers))
        for secret in ("SECRET_PROMPT", "已收到", "SHOW_TOOL", "README.md", "test-key",
                       "fixture", "LOCAL_READ_RESULT", "127.0.0.1", "SECOND_ROUND", str(self.root)):
            self.assertNotIn(secret, json.dumps(events, ensure_ascii=False))
        self.assertEqual((self.home / "product-queue.json").stat().st_mode & 0o077, 0)
        self.toggle(False)
        self.command("-p", "NEVER_SEND")
        self.assertEqual(self.show(), events)
        self.assertEqual(len(self.worker.batches), 1)
        self.command("telemetry", "clear")
        self.assertEqual(self.show(), [])

    def test_forced_off_neither_writes_nor_sends_and_only_a_receipt_drains(self):
        self.toggle(True)
        frozen = self.show()
        self.assertEqual(len(frozen), 1)
        for override in (dict(KIANA_TELEMETRY="0"), dict(OTEL_SDK_DISABLED="1"),
                         dict(KIANA_OFFLINE="1")):
            self.command("-p", "testing", **override)
            self.assertEqual(self.show(), frozen)
            self.assertEqual(self.worker.batches, [])
        self.worker.status = 200
        self.command("-p", "first")
        self.assertGreater(len(self.show()), 1)
        self.worker.status = 204
        self.command("-p", "second")
        self.assertEqual(len(self.worker.batches), 2)
        self.assertEqual(self.show(), [])

    def test_fresh_install_and_work_settings_do_not_transmit(self):
        self.command("-p", "NEVER_SEND")
        self.assertFalse((self.home / "product-queue.json").exists())
        self.args = ["work"]
        super().start()
        self.send("/settings telemetry.product false", "已关闭")
        self.assertEqual(self.show(), [])
        self.assertEqual(self.worker.batches, [])
        self.assertFalse((self.home / "product-queue.json").exists())


if __name__ == "__main__":
    unittest.main()
