"""Disposable PTY for a CLI already enrolled in the loopback test service."""
import fcntl
import os
import pty
import re
import select
import struct
import subprocess
import sys
import termios
import time

def check(exercise, *flags, entry=("--app","agent"), title="Kiana Agent"):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 38, 126, 0, 0))
    client = subprocess.Popen([sys.argv[1], *entry, *flags], stdin=slave, stdout=slave, stderr=slave,
                              env=dict(os.environ, KIANA_LANG="zh"), start_new_session=True)
    os.close(slave)
    seen = bytearray()

    def expect(text, keystroke="", timeout=15):
        if keystroke:
            os.write(master, keystroke.encode())
        frame = bytearray()
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline and client.poll() is None:
            if not select.select([master], [], [], 0.05)[0]:
                continue
            part = os.read(master, 65536)
            frame.extend(part)
            seen.extend(part)
            if not frame.endswith(b"\x1b[?2026l"):
                continue
            view = re.sub(r"\x1b\[[?0-9;>]*[A-Za-z~]", "", frame.decode(errors="replace"))
            if text in view:
                return view
        visible = re.sub(r"\x1b\[[?0-9;>]*[A-Za-z~]", "", frame.decode(errors="replace"))
        if "kds1." in visible or "operator-key" in visible:
            raise AssertionError("unexpected credential in frame")
        raise AssertionError(f"missing {text!r}, exit={client.poll()}, last output={visible[-900:]}")

    def command(text, result):
        return expect(result, "\x1b[200~"+text+"\x1b[201~\r")

    try:
        expect(title)
        reply = exercise(command, expect)
        if "Enter 发送" not in reply:
            expect("Enter 发送")
        os.write(master, b"\x04")
        client.wait(timeout=8)
        assert client.returncode == 0
        assert b"kds1." not in seen and b"operator-key" not in seen
    finally:
        os.close(master)
        if client.poll() is None:
            client.kill()
            client.wait()
