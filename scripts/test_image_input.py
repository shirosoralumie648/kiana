#!/usr/bin/env python3
"""End-to-end checks for image/PDF projection, recovery, diagnostics and TUI vision switch."""
from __future__ import annotations

import json
import fcntl
import os
import pty
import re
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import unicodedata
import unittest
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import test_work_team_tui as work
from try_personal_desk import local_binary

ANSI_RE = re.compile(r"\x1b\[[?0-9;>]*[A-Za-z~]")
OSC_RE = re.compile(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")
PLACEHOLDER_FRAGMENT = "当前模型看不到"
IMAGE_PLACEHOLDER_NOTE = "当前模型看不到这张图"
MODEL_SWITCH_NOTICE = "已切换至"
QUOTE_HEADING = "切换模型报价"
IDLE_PLACEHOLDER = "描述任务"


def strip_ansi(data: bytes) -> str:
    text = OSC_RE.sub("", data.decode(errors="replace"))
    return ANSI_RE.sub("", text)


def char_width(ch: str) -> int:
    return 2 if unicodedata.east_asian_width(ch) in ("W", "F") else 1


class TerminalScreen:
    """Minimal VT100 screen grid for cursor-diffed TUI repaints."""

    def __init__(self, rows: int, cols: int):
        self.rows = rows
        self.cols = cols
        self.grid = [[" "] * cols for _ in range(rows)]
        self.row = 0
        self.col = 0
        self.buf = bytearray()

    def resize(self, rows: int, cols: int):
        grid = [[" "] * cols for _ in range(rows)]
        for r in range(min(self.rows, rows)):
            for c in range(min(self.cols, cols)):
                grid[r][c] = self.grid[r][c]
        self.rows, self.cols, self.grid = rows, cols, grid
        self.row = min(self.row, rows - 1)
        self.col = min(self.col, cols - 1)

    def scroll_up(self, count: int = 1):
        for _ in range(count):
            self.grid.pop(0)
            self.grid.append([" "] * self.cols)

    def put_char(self, ch: str):
        w = char_width(ch)
        if w <= 0:
            return
        if self.col + w > self.cols:
            self.col = 0
            self.row += 1
        if self.row >= self.rows:
            self.scroll_up(self.row - self.rows + 1)
            self.row = self.rows - 1
        self.grid[self.row][self.col] = ch
        if w == 2 and self.col + 1 < self.cols:
            self.grid[self.row][self.col + 1] = ""
        self.col += w

    def csi(self, params: str, final: str):
        private = params.startswith(("?", ">", "<", "="))
        nums = [int(n) if n.isdigit() else 0 for n in params.lstrip("?>=<").split(";") if n != ""] or [0]
        n = nums[0] or 1
        if final == "H" or final == "f":
            r = (nums[0] or 1) - 1 if len(nums) >= 1 else 0
            c = (nums[1] or 1) - 1 if len(nums) >= 2 else 0
            self.row = max(0, min(self.rows - 1, r))
            self.col = max(0, min(self.cols - 1, c))
        elif final == "A":
            self.row = max(0, self.row - n)
        elif final in ("B", "e"):
            self.row = min(self.rows - 1, self.row + n)
        elif final in ("C", "a"):
            self.col = min(self.cols - 1, self.col + n)
        elif final == "D":
            self.col = max(0, self.col - n)
        elif final == "E":
            self.row = min(self.rows - 1, self.row + n)
            self.col = 0
        elif final == "F":
            self.row = max(0, self.row - n)
            self.col = 0
        elif final in ("G", "`"):
            self.col = max(0, min(self.cols - 1, n - 1))
        elif final == "d":
            self.row = max(0, min(self.rows - 1, n - 1))
        elif final == "K" and not private:
            mode = nums[0]
            if mode == 0:
                for c in range(self.col, self.cols):
                    self.grid[self.row][c] = " "
            elif mode == 1:
                for c in range(0, min(self.cols, self.col + 1)):
                    self.grid[self.row][c] = " "
            elif mode == 2:
                self.grid[self.row] = [" "] * self.cols
        elif final == "J" and not private:
            mode = nums[0]
            if mode == 0:
                for r in range(self.row, self.rows):
                    start = self.col if r == self.row else 0
                    for c in range(start, self.cols):
                        self.grid[r][c] = " "
            elif mode == 1:
                for r in range(0, self.row + 1):
                    end = self.col if r == self.row else self.cols - 1
                    for c in range(0, min(self.cols, end + 1)):
                        self.grid[r][c] = " "
            elif mode == 2:
                self.grid = [[" "] * self.cols for _ in range(self.rows)]
        elif final == "X":
            for c in range(self.col, min(self.cols, self.col + n)):
                self.grid[self.row][c] = " "
        elif final == "S":
            self.scroll_up(n)
        elif final == "T":
            for _ in range(n):
                self.grid.pop()
                self.grid.insert(0, [" "] * self.cols)

    def feed(self, data: bytes):
        self.buf.extend(data)
        buf = self.buf
        n = len(buf)
        i = 0
        while i < n:
            b = buf[i]
            if b == 0x1B:
                if i + 1 >= n:
                    break
                kind = buf[i + 1]
                if kind == ord("["):
                    j = i + 2
                    while j < n and 0x30 <= buf[j] <= 0x3F:
                        j += 1
                    while j < n and 0x20 <= buf[j] <= 0x2F:
                        j += 1
                    if j >= n:
                        break
                    if 0x40 <= buf[j] <= 0x7E:
                        self.csi(buf[i + 2 : j].decode("ascii", errors="ignore"), chr(buf[j]))
                    i = j + 1
                    continue
                if kind in (ord("]"), ord("P"), ord("_"), ord("^"), ord("X")):
                    j = i + 2
                    while j < n:
                        if buf[j] == 0x07:
                            break
                        if buf[j] == 0x1B and j + 1 < n and buf[j + 1] == ord("\\"):
                            break
                        j += 1
                    if j >= n:
                        break
                    i = j + 2 if buf[j] == 0x1B else j + 1
                    continue
                i += 2
                continue
            if b == 13:
                self.col = 0
                i += 1
            elif b == 10:
                self.row += 1
                if self.row >= self.rows:
                    self.scroll_up(1)
                    self.row = self.rows - 1
                i += 1
            elif b == 8:
                self.col = max(0, self.col - 1)
                i += 1
            elif b == 9:
                self.col = min(self.cols - 1, (self.col // 8 + 1) * 8)
                i += 1
            elif b < 32 or b == 127:
                i += 1
            else:
                need = 1 if b < 0x80 else 2 if b >> 5 == 0b110 else 3 if b >> 4 == 0b1110 else 4
                if i + need > n:
                    break
                self.put_char(buf[i : i + need].decode("utf-8", errors="replace"))
                i += need
        self.buf = buf[i:]

    def text(self) -> str:
        return "\n".join("".join(row).rstrip() for row in self.grid)


def png_chunk(kind: bytes, payload: bytes) -> bytes:
    crc = zlib.crc32(kind + payload) & 0xFFFFFFFF
    return struct.pack(">I", len(payload)) + kind + payload + struct.pack(">I", crc)


def sample_png() -> bytes:
    scanlines = b"".join(b"\x00" + b"\x12\x34\x56" * 64 for _ in range(64))
    return (
        b"\x89PNG\r\n\x1a\n"
        + png_chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 2, 0, 0, 0))
        + png_chunk(b"IDAT", zlib.compress(scanlines))
        + png_chunk(b"IEND", b"")
    )


def make_pdf(content_ops: bytes) -> bytes:
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        b"/Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>",
        b"<< /Length " + str(len(content_ops)).encode() + b" >>\nstream\n" + content_ops + b"\nendstream",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]
    out = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for index, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += f"{index} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objects) + 1}\n".encode() + b"0000000000 65535 f \n"
    for offset in offsets:
        out += f"{offset:010d} 00000 n \n".encode()
    out += (
        f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    )
    return bytes(out)


def fake_poppler_dir(root: Path) -> Path:
    """Small Poppler stand-ins so the PDF CLI test still exercises Kiana without poppler-utils."""
    bin_dir = root / "fake-poppler"
    bin_dir.mkdir()
    (bin_dir / "page.png").write_bytes(sample_png())
    scripts = {
        "pdfinfo": "print('Pages: 1')\n",
        "pdftotext": (
            "import sys\n"
            "data = open(sys.argv[-2], 'rb').read()\n"
            "text = 'Hello PDF AlphaBeta 244\\n\\f' if b'Hello PDF AlphaBeta 244' in data else '\\f'\n"
            "sys.stdout.write(text)\n"
        ),
        "pdftoppm": (
            "import os, shutil, sys\n"
            "args = sys.argv[1:]\n"
            "start = int(args[args.index('-f') + 1])\n"
            "end = int(args[args.index('-l') + 1])\n"
            "prefix = args[-1]\n"
            "source = os.path.join(os.path.dirname(os.path.realpath(__file__)), 'page.png')\n"
            "for page in range(start, end + 1):\n"
            "    shutil.copyfile(source, f'{prefix}-{page}.png')\n"
        ),
    }
    for name, body in scripts.items():
        script = bin_dir / name
        script.write_text(f"#!{sys.executable}\n{body}", encoding="utf-8")
        script.chmod(0o755)
    return bin_dir


def has_image_part(value) -> bool:
    if isinstance(value, dict):
        if value.get("type") in ("image", "image_url"):
            return True
        return any(has_image_part(item) for item in value.values())
    if isinstance(value, list):
        return any(has_image_part(item) for item in value)
    return False


def image_part_count(value) -> int:
    if isinstance(value, dict):
        return int(value.get("type") in ("image", "image_url")) + sum(
            image_part_count(item) for item in value.values()
        )
    if isinstance(value, list):
        return sum(image_part_count(item) for item in value)
    return 0


def image_urls(value) -> list[str]:
    found: list[str] = []
    if isinstance(value, dict):
        if value.get("type") == "image_url":
            image = value.get("image_url")
            url = image.get("url") if isinstance(image, dict) else image
            if isinstance(url, str):
                found.append(url)
        for item in value.values():
            found.extend(image_urls(item))
    elif isinstance(value, list):
        for item in value:
            found.extend(image_urls(item))
    return found


def message_text(message) -> str:
    content = message.get("content") if isinstance(message, dict) else None
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return "".join(part.get("text", "") for part in content if isinstance(part, dict))
    return ""


def last_user_and_tools(obj: dict) -> tuple[str, bool, str]:
    messages = obj.get("messages") if isinstance(obj, dict) else None
    if not isinstance(messages, list):
        return "", False, ""
    user_indexes = [i for i, m in enumerate(messages) if isinstance(m, dict) and m.get("role") == "user"]
    if not user_indexes:
        return "", False, ""
    last = user_indexes[-1]
    tools = [m for m in messages[last + 1:] if isinstance(m, dict) and m.get("role") == "tool"]
    tool_text = "\n".join(message_text(m) for m in tools)
    return message_text(messages[last]), bool(tools), tool_text


def current_turn_has_user_message_text(obj: dict, needle: str) -> bool:
    messages = obj.get("messages") if isinstance(obj, dict) else None
    if not isinstance(messages, list):
        return False
    last_assistant = max(
        (index for index, message in enumerate(messages)
         if isinstance(message, dict) and message.get("role") == "assistant"),
        default=-1,
    )
    return any(
        isinstance(message, dict)
        and message.get("role") == "user"
        and needle in message_text(message)
        for message in messages[last_assistant + 1:]
    )


class ImageModelHandler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def chunk(self, delta, finish=None, model="local-chat"):
        chunk = dict(
            id="image-e2e",
            model=model,
            created=0,
            object="chat.completion.chunk",
            choices=[dict(index=0, delta={"role": "assistant", **delta}, finish_reason=finish)],
            usage=dict(prompt_tokens=11, completion_tokens=2, total_tokens=13),
        )
        self.wfile.write(("data: " + json.dumps(chunk, ensure_ascii=False) + "\n\n").encode())
        self.wfile.flush()

    def complete_response(self, stage):
        index = getattr(self, "response_index", None)
        if index is not None:
            self.server.response_stages[index] = f"complete:{stage}"

    def reply_text(self, text, model, stage="text"):
        self.chunk({"content": text}, "stop", model)
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()
        self.complete_response(stage)

    def reply_tool(self, name, args, model):
        self.server.call_seq += 1
        call_id = f"call_{self.server.call_seq}"
        tool = dict(
            tool_calls=[
                dict(index=0, id=call_id, type="function",
                     function=dict(name=name, arguments=json.dumps(args)))
            ]
        )
        self.chunk(tool, "tool_calls", model)
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()
        self.complete_response("tool")

    def do_POST(self):
        raw_bytes = self.rfile.read(int(self.headers.get("content-length", "0")))
        raw_text = raw_bytes.decode("utf-8", errors="replace")
        if not self.path.rstrip("/").endswith("/chat/completions"):
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        obj = json.loads(raw_text)
        self.server.requests.append((self.path, raw_text, obj))
        self.response_index = len(self.server.requests) - 1
        self.server.response_stages.append("request_received")
        if self.server.http_status is not None:
            body = json.dumps({"error": {"message": self.server.http_message}}).encode()
            self.send_response(self.server.http_status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            self.complete_response("http_error")
            return
        model = obj.get("model", "local-chat")
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()
        self.server.response_stages[self.response_index] = "stream_started"
        user_text, after_tool, _ = last_user_and_tools(obj)
        try:
            if "1+1" in user_text:
                self.reply_text("TEXT_MATH_OK_2", model)
            elif has_image_part(obj):
                self.reply_text("VISION_SAW_IMAGE", model)
            elif "READ_TEXT_PDF" in user_text:
                if not after_tool:
                    self.reply_tool("read", {"path": "text.pdf"}, model)
                elif "Hello PDF AlphaBeta 244" in raw_text and not has_image_part(obj):
                    self.reply_text("PDF_TEXT_SEEN_OK", model)
                else:
                    self.reply_text("PDF_TEXT_MISSING", model)
            elif "READ_SCAN_PDF" in user_text:
                if not after_tool:
                    self.reply_tool("read", {"path": "scan.pdf"}, model)
                elif PLACEHOLDER_FRAGMENT in raw_text and not has_image_part(obj):
                    self.reply_text("SCAN_HANDLED_OK", model)
                else:
                    self.reply_text("SCAN_FAILED", model)
            elif "SHOW_PNG" in user_text:
                if not after_tool:
                    self.reply_tool("read", {"path": "pic.png"}, model)
                else:
                    self.reply_text("TEXT_STEP_DONE", model)
            elif current_turn_has_user_message_text(obj, "切回文字模型验证"):
                self.reply_text("BACK_ON_TEXT_OK", model, stage="back_on_text")
            else:
                self.reply_text("OK_DONE", model, stage="default")
        except (BrokenPipeError, ConnectionResetError):
            pass


class ImageInputTest(unittest.TestCase):
    def setUp(self):
        self.binary = Path(os.environ.get("KIANA_TEST_BIN") or local_binary()).resolve()
        self.assertTrue(
            self.binary.is_file(),
            f"找不到 Kiana 二进制 {self.binary}；请先 cargo build -p kiana-coding-agent --bin kiana 或设置 KIANA_TEST_BIN",
        )
        self.tmp = tempfile.TemporaryDirectory(prefix="kiana-img-e2e-")
        self.addCleanup(self.tmp.cleanup)
        root = Path(self.tmp.name)
        self.project = root / "proj"
        self.agent = root / "agent"
        self.state = root / "state"
        self.project.mkdir(parents=True)
        self.agent.mkdir(mode=0o700)
        self.state.mkdir(parents=True)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), ImageModelHandler)
        self.server.requests = []
        self.server.response_stages = []
        self.server.http_status = None
        self.server.http_message = ""
        self.server.call_seq = 0
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

        provider = {
            "api": "openai-completions",
            "baseUrl": f"http://127.0.0.1:{self.server.server_port}/v1",
            "apiKey": "test-key",
            "models": [
                {
                    "id": "local-chat",
                    "name": "Local Chat",
                    "input": ["text"],
                    "contextWindow": 64000,
                    "maxTokens": 2048,
                },
                {
                    "id": "local-vision",
                    "name": "Local Vision",
                    "input": ["text", "image"],
                    "contextWindow": 64000,
                    "maxTokens": 2048,
                },
            ],
        }
        (self.agent / "models.json").write_text(
            json.dumps({"providers": {"fixture": provider}}), encoding="utf-8"
        )
        (self.agent / "settings.json").write_text(
            json.dumps({
                "defaultProvider": "fixture",
                "defaultModel": "local-chat",
                "retry": {"enabled": False, "maxRetries": 0},
            }),
            encoding="utf-8",
        )
        (self.project / "pic.png").write_bytes(sample_png())
        (self.project / "text.pdf").write_bytes(
            make_pdf(b"BT /F1 12 Tf 72 720 Td (Hello PDF AlphaBeta 244) Tj ET")
        )
        (self.project / "scan.pdf").write_bytes(make_pdf(b""))

        path = os.environ["PATH"]
        if not all(shutil.which(tool) for tool in ("pdfinfo", "pdftotext", "pdftoppm")):
            path = f"{fake_poppler_dir(root)}{os.pathsep}{path}"
        self.env = dict(
            PATH=path,
            HOME=str(root),
            USERPROFILE=str(root),
            LANG="C.UTF-8", KIANA_LANG="zh",
            KIANA_CODING_AGENT_DIR=str(self.agent),
            KIANA_CONTINUITY_DIR=str(self.state),
            KIANA_CODEX_BIN=str(root / "absent"),
            TERM="xterm-256color",
            NO_PROXY="127.0.0.1,localhost",
            no_proxy="127.0.0.1,localhost",
            KIANA_OFFLINE="1",
            KIANA_TELEMETRY="0",
            OTEL_SDK_DISABLED="true",
            KIANA_KEEP_ALIVE="0",
        )

    def cli(self, *args):
        return subprocess.run(
            [str(self.binary), "--offline", *args],
            cwd=self.project,
            env=self.env,
            capture_output=True,
            text=True,
            timeout=60,
        )

    def session_files(self):
        candidates = list((self.agent / "sessions").rglob("*.jsonl"))
        if not candidates:
            candidates = [p for p in self.agent.rglob("*.jsonl") if p.stat().st_size > 0]
        result = []
        for path in candidates:
            try:
                first = path.read_text(encoding="utf-8", errors="replace").splitlines()[0]
                if json.loads(first).get("type") == "session":
                    result.append(path)
            except (OSError, IndexError, ValueError):
                continue
        return sorted(result, key=lambda p: p.stat().st_mtime)

    def latest_session_file(self):
        files = self.session_files()
        self.assertTrue(files, "没有找到会话 .jsonl 文件")
        return files[-1]

    @staticmethod
    def jsonl_rows(path):
        return [
            json.loads(line)
            for line in path.read_text(encoding="utf-8").splitlines()
            if line.strip()
        ]

    @staticmethod
    def find_image_data(value):
        if isinstance(value, dict):
            if value.get("type") == "image" and isinstance(value.get("data"), str):
                return value["data"]
            for item in value.values():
                found = ImageInputTest.find_image_data(item)
                if found is not None:
                    return found
        elif isinstance(value, list):
            for item in value:
                found = ImageInputTest.find_image_data(item)
                if found is not None:
                    return found
        return None

    def assert_request_ok(self, result, needle):
        self.assertEqual(
            result.returncode,
            0,
            f"CLI exit={result.returncode}\nstdout={result.stdout!r}\nstderr={result.stderr!r}",
        )
        self.assertIn(needle, result.stdout)

    def poison_last_assistant_vision_error(self, path):
        lines = path.read_text(encoding="utf-8").splitlines()
        changed = False
        for index in range(len(lines) - 1, -1, -1):
            row = json.loads(lines[index])
            message = row.get("message")
            if isinstance(message, dict) and message.get("role") == "assistant":
                message["stopReason"] = "error"
                message["errorMessage"] = (
                    "model local-chat does not support the request: "
                    "missing manifest:vision, adapter:vision"
                )
                lines[index] = json.dumps(row, ensure_ascii=False)
                changed = True
                break
        self.assertTrue(changed, "会话里没有可改写的 assistant 消息")
        path.write_text("\n".join(lines) + "\n", encoding="utf-8")

    def test_cli_png_text_model_continues_recovers_and_restores_on_vision(self):
        n0 = len(self.server.requests)
        r1 = self.cli("-p", "SHOW_PNG 读图")
        self.assert_request_ok(r1, "TEXT_STEP_DONE")
        batch = self.server.requests[n0:]
        self.assertGreaterEqual(len(batch), 2)
        self.assertFalse(any(has_image_part(item[2]) for item in batch))
        self.assertTrue(any(PLACEHOLDER_FRAGMENT in item[1] for item in batch))

        jsonl = self.latest_session_file()
        img_data = self.find_image_data(self.jsonl_rows(jsonl))
        self.assertTrue(img_data, ".jsonl 里应保存原始图片块 data")

        r2 = self.cli("--session", str(jsonl), "-p", "只用文字回答：1+1 等于几")
        self.assert_request_ok(r2, "TEXT_MATH_OK_2")

        self.poison_last_assistant_vision_error(jsonl)
        r3 = self.cli("--session", str(jsonl), "-p", "只用文字回答：1+1 等于几")
        self.assert_request_ok(r3, "TEXT_MATH_OK_2")

        n1 = len(self.server.requests)
        r4 = self.cli(
            "--provider",
            "fixture",
            "--model",
            "local-vision",
            "--session",
            str(jsonl),
            "-p",
            "这张图里有什么？",
        )
        self.assert_request_ok(r4, "VISION_SAW_IMAGE")
        tail = [item for item in self.server.requests[n1:] if item[0].endswith("/chat/completions")]
        self.assertTrue(tail, "切换视觉模型后应有模型请求")
        urls = [url for item in tail for url in image_urls(item[2])]
        self.assertTrue(
            any(url.startswith("data:image/") and url.split(",", 1)[-1] == img_data for url in urls),
            "切到视觉模型后应把历史原图 base64 原样带回请求",
        )

    def test_cli_text_pdf_and_scanned_pdf_on_text_model(self):
        n0 = len(self.server.requests)
        r1 = self.cli("-p", "READ_TEXT_PDF 读文字PDF")
        self.assert_request_ok(r1, "PDF_TEXT_SEEN_OK")
        text_batch = self.server.requests[n0:]
        self.assertTrue(text_batch)
        self.assertFalse(any(has_image_part(item[2]) for item in text_batch))
        self.assertTrue(any("Hello PDF AlphaBeta 244" in item[1] for item in text_batch))

        n1 = len(self.server.requests)
        r2 = self.cli("-p", "READ_SCAN_PDF 读扫描PDF")
        self.assert_request_ok(r2, "SCAN_HANDLED_OK")
        scan_batch = self.server.requests[n1:]
        self.assertGreaterEqual(len(scan_batch), 2)
        self.assertFalse(any(has_image_part(item[2]) for item in scan_batch))
        self.assertTrue(any(PLACEHOLDER_FRAGMENT in item[1] for item in scan_batch))
        latest = self.latest_session_file()
        self.assertTrue(
            self.find_image_data(self.jsonl_rows(latest)),
            "扫描 PDF 渲染出的图片块仍保存在会话历史里",
        )

    def test_cli_401_429_reason_and_secret_redaction(self):
        self.server.http_status = 401
        self.server.http_message = "invalid api key sk-LIVESECRET123 (image model)"
        r401 = self.cli("-p", "hello")
        self.assertEqual(r401.returncode, 1, f"stdout={r401.stdout!r} stderr={r401.stderr!r}")
        err = r401.stderr.strip()
        self.assertTrue(err.startswith("密钥无效"), f"期望保留 401 密钥原因，实际 stderr={r401.stderr!r}")
        self.assertNotIn("没能核对这个型号", err)
        self.assertIn("密钥", err)
        self.assertIn("重试", err)
        self.assertEqual(err.count("\n"), 0, f"期望单行错误，实际 stderr={r401.stderr!r}")
        for forbidden in ("LIVESECRET", "sk-", "检查上游", "不支持图片", "/login", "/model"):
            self.assertNotIn(forbidden, r401.stderr)

        self.server.http_status = 429
        self.server.http_message = "rate limit exceeded sk-LIVESECRET123 quota"
        r429 = self.cli("-p", "hello")
        self.assertEqual(r429.returncode, 1, f"stdout={r429.stdout!r} stderr={r429.stderr!r}")
        self.assertIn("限流", r429.stderr)
        self.assertNotIn("LIVESECRET", r429.stderr)
        self.assertNotIn("sk-", r429.stderr)

    def size(self, rows, cols):
        self.screen.resize(rows, cols)
        fcntl.ioctl(self.master, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

    def press(self, data):
        os.write(self.master, data.encode())

    def terminate_tui(self):
        proc = getattr(self, "proc", None)
        if proc is not None and proc.poll() is None:
            proc.terminate()
            work.drain_pty(self.master, lambda: proc.poll() is not None, time.monotonic() + 10)
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=10)

    def pump_until(self, pred, timeout=30, desc="", after_paint=None, diagnostic=None):
        deadline = time.monotonic() + timeout

        def fail(message, screen):
            detail = f"{message}\n{diagnostic()}" if diagnostic else f"{message}\n--- 当前屏幕 ---\n{screen}"
            self.fail(detail)

        while True:
            screen = self.screen.text()
            painted = work.complete_paint(bytes(self.raw))
            if after_paint is not None:
                painted = painted and len(self.raw) > after_paint
            if painted and pred(screen):
                return screen
            if time.monotonic() >= deadline:
                fail(f"TUI 超时未满足条件 ({desc})，exit={self.proc.poll()}", screen)
            if self.proc.poll() is not None and not select.select([self.master], [], [], 0)[0]:
                fail(f"TUI 提前退出 exit={self.proc.poll()}，未满足 ({desc})", screen)
            if select.select([self.master], [], [], 0.1)[0]:
                try:
                    data = os.read(self.master, 65536)
                except OSError as error:
                    fail(f"TUI PTY 读取失败 ({desc}): {error}", screen)
                if not data:
                    fail(f"TUI PTY EOF，未满足 ({desc})", screen)
                self.raw.extend(data)
                self.screen.feed(data)

    def request_diagnostic(self, start, expected_model):
        requests = self.server.requests[start:]
        stages = self.server.response_stages[start:]
        model_matches = bool(requests) and all(
            request[2].get("model") == expected_model for request in requests
        )
        images = sum(image_part_count(request[2]) for request in requests)
        stage = stages[-1] if stages else "not_received"
        return (
            f"request_count={len(requests)} expected_model={model_matches} "
            f"image_parts={images} response_stage={stage}"
        )

    def send_prompt(self, text, expected, *, diagnostic_model=None):
        request_start = len(self.server.requests)
        self.press("\x1b[200~" + text + "\x1b[201~\r")
        diagnostic = None
        if diagnostic_model is not None:
            def safe_diagnostics():
                return self.request_diagnostic(request_start, diagnostic_model)

            diagnostic = safe_diagnostics
        desc = "文字模型应答并回到空闲状态" if diagnostic_model else f"提示词 {text} 完成且回到空闲状态"
        return self.pump_until(
            lambda s: expected in s and IDLE_PLACEHOLDER in s,
            timeout=45,
            desc=desc,
            diagnostic=diagnostic if diagnostic_model is not None else None,
        )

    def switch_via_vision_picker(self, target_model):
        self.press("\x1b[200~/model vision\x1b[201~\r")
        screen = self.pump_until(
            lambda s: "local-vision" in s and "支持图片" in s and "Enter 仅本会话切换" in s,
            timeout=20,
            desc="/model vision 选择器",
        )
        rows = [line for line in screen.splitlines() if "openai-completions" in line]
        self.assertTrue(rows, screen)
        self.assertTrue(all("local-vision" in line for line in rows), screen)
        self.assertFalse(any("local-chat" in line for line in rows), screen)

        self.press("\x1b")
        self.pump_until(
            lambda s: IDLE_PLACEHOLDER in s and "Enter 仅本会话切换" not in s,
            timeout=10,
            desc="Esc 关闭 vision 选择器",
        )
        self.press("\x1b[200~/model\x1b[201~\r")
        plain = self.pump_until(
            lambda s: "openai-completions" in s and IDLE_PLACEHOLDER not in s,
            timeout=20,
            desc="普通 /model 选择器",
        )
        self.assertIn("local-chat", plain)
        self.assertNotIn("Enter 仅本会话切换", plain)
        self.press("\x1b")
        self.pump_until(
            lambda s: IDLE_PLACEHOLDER in s and "openai-completions" not in s,
            timeout=10,
            desc="Esc 关闭普通模型选择器",
        )

        self.press("\x1b[200~/model vision\x1b[201~\r")
        self.pump_until(
            lambda s: "local-vision" in s and "支持图片" in s and "Enter 仅本会话切换" in s,
            timeout=20,
            desc="重新打开 /model vision 选择器",
        )
        self.press("\r")
        self.pump_until(
            lambda s: QUOTE_HEADING in s and "仅本会话" in s and "Enter 确认切换" in s,
            timeout=20,
            desc="仅本会话切换报价框",
        )
        self.press("\r")
        self.pump_until(
            lambda s: f"{MODEL_SWITCH_NOTICE} fixture/{target_model}" in s and IDLE_PLACEHOLDER in s,
            timeout=20,
            desc=f"模型切换完成提示 {target_model}",
        )

    def switch_back_direct(self, target_model):
        self.press(f"\x1b[200~/model fixture/{target_model}\x1b[201~\r")
        self.pump_until(
            lambda s: QUOTE_HEADING in s
            and f"fixture/{target_model}" in s
            and "Enter 确认切换" in s,
            timeout=20,
            desc="直接切换模型报价框",
        )
        self.press("\r")
        self.pump_until(
            lambda s: f"{MODEL_SWITCH_NOTICE} fixture/{target_model}" in s and IDLE_PLACEHOLDER in s,
            timeout=20,
            desc=f"模型切换完成提示 {target_model}",
        )

    def test_tui_pty_image_warning_switch_roundtrip(self):
        self.master, slave = pty.openpty()
        self.screen = TerminalScreen(40, 120)
        self.size(40, 120)
        self.proc = subprocess.Popen(
            [str(self.binary), "--offline", "--app", "agent"],
            env=self.env,
            cwd=self.project,
            stdin=slave,
            stdout=slave,
            stderr=slave,
            start_new_session=True,
        )
        os.close(slave)
        self.addCleanup(os.close, self.master)
        self.addCleanup(self.terminate_tui)
        self.raw = bytearray()

        self.pump_until(lambda s: "Kiana Agent" in s, timeout=40, desc="TUI 启动")
        self.pump_until(lambda s: IDLE_PLACEHOLDER in s, timeout=30, desc="启动后空闲输入框")

        self.send_prompt("SHOW_PNG 读图", "TEXT_STEP_DONE")
        self.pump_until(
            lambda s: IMAGE_PLACEHOLDER_NOTE in s and "换一个能看图的模型" in s and "图片" in s,
            timeout=30,
            desc="纯文字模型下显示图片行与原图保留提示",
        )

        self.send_prompt("只用文字回答：1+1 等于几", "TEXT_MATH_OK_2")

        settings_before = (self.agent / "settings.json").read_bytes()
        self.switch_via_vision_picker("local-vision")
        self.send_prompt("这张图里有什么？", "VISION_SAW_IMAGE")
        self.assertEqual((self.agent / "settings.json").read_bytes(), settings_before)
        self.assertNotIn(IMAGE_PLACEHOLDER_NOTE, self.screen.text())
        for _ in range(8):
            if "图片 1 张" in self.screen.text():
                break
            before_page = len(self.raw)
            self.press("\x1b[5~")
            self.pump_until(
                lambda s: True,
                timeout=10,
                desc="PageUp 查找视觉模型下的图片行",
                after_paint=before_page,
            )
        self.assertIn("图片 1 张", self.screen.text())
        self.assertNotIn(IMAGE_PLACEHOLDER_NOTE, self.screen.text())
        before_bottom = len(self.raw)
        self.press("\x1b")
        self.pump_until(
            lambda s: IDLE_PLACEHOLDER in s,
            timeout=10,
            desc="回到视觉模型输入框底部",
            after_paint=before_bottom,
        )

        self.switch_back_direct("local-chat")
        self.assertEqual((self.agent / "settings.json").read_bytes(), settings_before)

        n_back = len(self.server.requests)
        self.send_prompt("切回文字模型验证", "BACK_ON_TEXT_OK", diagnostic_model="local-chat")
        back_batch = self.server.requests[n_back:]
        self.assertTrue(back_batch)
        self.assertTrue(
            any(
                current_turn_has_user_message_text(item[2], "切回文字模型验证")
                for item in back_batch
            ),
            "文字模型请求没有当前用户输入",
        )
        self.assertTrue(
            all(item[2].get("model") == "local-chat" for item in back_batch),
            "回切后的请求型号与夹具不符",
        )
        self.assertFalse(any(has_image_part(item[2]) for item in back_batch))
        self.assertTrue(any(PLACEHOLDER_FRAGMENT in item[1] for item in back_batch))

        self.assertIn(IMAGE_PLACEHOLDER_NOTE, self.screen.text())

        self.size(40, 118)
        after_resize = len(self.raw)
        self.pump_until(
            lambda s: IDLE_PLACEHOLDER in s,
            timeout=20,
            desc="窗口缩放后完成重绘",
            after_paint=after_resize,
        )
        for _ in range(8):
            if IMAGE_PLACEHOLDER_NOTE in self.screen.text():
                break
            before_page = len(self.raw)
            self.press("\x1b[5~")
            self.pump_until(
                lambda s: True,
                timeout=10,
                desc="PageUp 查找图片提示",
                after_paint=before_page,
            )
        self.assertIn(IMAGE_PLACEHOLDER_NOTE, self.screen.text())
        before_bottom = len(self.raw)
        self.press("\x1b")
        self.pump_until(
            lambda s: IDLE_PLACEHOLDER in s,
            timeout=10,
            desc="回到输入框底部",
            after_paint=before_bottom,
        )

        self.press("\x04")
        code, tail = work.wait_for_pty_exit(self.proc, self.master, 10)
        self.raw.extend(tail)
        self.screen.feed(tail)
        self.assertEqual(code, 0, self.screen.text()[-2000:])
        self.assertNotIn(b"test-key", bytes(self.raw))

        jsonl = self.latest_session_file()
        for extra_args, expect_note in (
            ([], True),
            (["--provider", "fixture", "--model", "local-vision"], False),
        ):
            self.master, slave = pty.openpty()
            self.screen = TerminalScreen(40, 120)
            self.raw = bytearray()
            self.proc = subprocess.Popen(
                [str(self.binary), "--offline", "--app", "agent", "--session", str(jsonl), *extra_args],
                env=self.env,
                cwd=self.project,
                stdin=slave,
                stdout=slave,
                stderr=slave,
                start_new_session=True,
            )
            os.close(slave)
            self.addCleanup(os.close, self.master)
            self.addCleanup(self.terminate_tui)
            self.size(40, 120)
            self.pump_until(lambda s: IDLE_PLACEHOLDER in s, timeout=40, desc="重开 TUI 回放历史")
            for _ in range(10):
                if "图片 1 张" in self.screen.text():
                    break
                before_page = len(self.raw)
                self.press("\x1b[5~")
                self.pump_until(
                    lambda s: True,
                    timeout=10,
                    desc="PageUp 查找回放图片行",
                    after_paint=before_page,
                )
            self.assertIn("图片 1 张", self.screen.text())
            if expect_note:
                self.assertIn(IMAGE_PLACEHOLDER_NOTE, self.screen.text())
            else:
                self.assertNotIn(IMAGE_PLACEHOLDER_NOTE, self.screen.text())
            before_bottom = len(self.raw)
            self.press("\x1b")
            self.pump_until(
                lambda s: IDLE_PLACEHOLDER in s,
                timeout=10,
                desc="回放后回到输入框底部",
                after_paint=before_bottom,
            )
            self.press("\x04")
            code, tail = work.wait_for_pty_exit(self.proc, self.master, 10)
            self.raw.extend(tail)
            self.screen.feed(tail)
            self.assertEqual(code, 0, self.screen.text()[-2000:])


if __name__ == "__main__":
    unittest.main()
