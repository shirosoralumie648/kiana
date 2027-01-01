#!/usr/bin/env python3
"""Exercise VTE keyboard encoding with a real GNOME Terminal on a private X server.

Run with KIANA_TEST_BIN=/path/to/kiana python3 scripts/smoke_gnome_terminal.py.
Requires gnome-terminal, Xvfb, xauth, dbus-run-session and xdotool.
"""
import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def smoke(home, binary):
    log = home / "frames"

    def frames():
        if not log.exists():
            return ""
        return re.sub(r"\x1b\[[0-9?;]*[A-Za-z]", "", log.read_text(errors="replace"))

    def expect(start, text):
        for _ in range(160):
            if text in frames()[start:]:
                return
            if process.poll() is not None:
                break
            time.sleep(0.05)
        raise AssertionError(f"missing {text!r}, terminal exit status {process.poll()}")

    def key(combo, text, typing=False):
        time.sleep(0.25)
        start = len(frames())
        x("type" if typing else "key", "--clearmodifiers", combo)
        expect(start, text)
        return start

    def x(*args):
        return subprocess.check_output(["xdotool", *args], text=True, timeout=5).strip()

    # Never send keys to an existing desktop, even when running the helper by hand.
    if not os.environ.get("XAUTHORITY", "").startswith(str(home / "tmp") + "/xvfb-run."):
        raise RuntimeError("expected the private xvfb-run display")
    process = subprocess.Popen(
        ["gnome-terminal", "--wait", "--geometry=110x33", "--",
         binary],
        env=dict(os.environ, KIANA_TUI_WRITE_LOG=str(log), KIANA_KEEP_ALIVE="0"),
    )
    try:
        expect(0, "Kiana Agent")
        window = x("search", "--onlyvisible", "--class", "[Gg]nome-terminal")
        assert window.isdigit()
        x("windowfocus", "--sync", window)
        assert x("getwindowfocus") == window
        key("noteA", "noteA", typing=True)
        key("ctrl+Tab", "Kiana Work")
        key("noteW", "noteW", typing=True)
        key("ctrl+Tab", "noteA")
        key("F12", "noteW")
        key("ctrl+6", "noteA")
        key("ctrl+u", "描述任务")
        key("/mo", "/model", typing=True)
        start = key("Tab", "/model")
        time.sleep(0.25)
        assert "Kiana Work" not in frames()[start:]
        for _ in range(5):
            key("ctrl+Tab", "Kiana Work")
            key("ctrl+Tab", "Kiana Agent")
        x("key", "ctrl+u", "Escape", "ctrl+c", "ctrl+c", "ctrl+d")
        process.wait(timeout=5)
        print("PASS GNOME Terminal: Ctrl+Tab, drafts, F12, Ctrl+6, Tab completion")
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=3)
        # 失败时也停掉可能遗留的后台终端，别让它带着子进程继续跑。
        for sock in (home / "agent" / "terminals").glob("*.sock"):
            subprocess.run([binary, "terminal", "--stop", "--name", sock.stem],
                           env=os.environ, timeout=10, check=False)


def main():
    if sys.argv[1:] == ["--private-display"]:
        smoke(Path.home(), os.environ["KIANA_TEST_BIN"])
        return
    binary = Path(os.environ["KIANA_TEST_BIN"]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        (home / "rt").mkdir(mode=0o700)
        (home / "tmp").mkdir(mode=0o700)
        env = dict(
            HOME=tmp, PATH=os.environ["PATH"], SHELL="/bin/bash", LANG="C.UTF-8", KIANA_LANG="zh",
            TMPDIR=str(home / "tmp"), XDG_SESSION_TYPE="x11", XDG_RUNTIME_DIR=str(home / "rt"),
            NO_AT_BRIDGE="1", GSETTINGS_BACKEND="memory", KIANA_TEST_BIN=str(binary),
            KIANA_CODING_AGENT_DIR=str(home / "agent"), KIANA_TELEMETRY="0",
            KIANA_OFFLINE="1", KIANA_SKIP_VERSION_CHECK="1", OTEL_SDK_DISABLED="true",
            KIANA_KEEP_ALIVE="0",
        )
        if "LD_LIBRARY_PATH" in os.environ:
            env["LD_LIBRARY_PATH"] = os.environ["LD_LIBRARY_PATH"]
        subprocess.run(
            ["xvfb-run", "-a", "-s", "-screen 0 1420x920x24", "dbus-run-session",
             "--", sys.executable, "-B", Path(__file__).resolve(), "--private-display"],
            env=env, cwd=home, check=True, timeout=60,
        )


if __name__ == "__main__":
    main()
