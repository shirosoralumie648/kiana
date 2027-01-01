#!/usr/bin/env python3
"""Drive a separate project terminal against the IDE's pending approval."""
import os
import pty
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from test_work_team_tui import Desk


def main():
    cli, mode = sys.argv[1:]
    terminal = Desk()
    terminal.master, slave = pty.openpty()
    terminal.size(36, 110)
    terminal.proc = subprocess.Popen(
        [cli, "--offline", "--app", "agent"],
        stdin=slave, stdout=slave, stderr=slave,
        env={**os.environ, "TERM": "xterm-256color", "KIANA_LANG": "zh"},
        close_fds=True,
    )
    os.close(slave)
    try:
        terminal.expect("需要你 1", 20)
        detail = terminal.key("\x1b[200~/approvals\x1b[201~\r", "允许这一次")
        assert "Kiana IDE" in detail and "本次派工都允许" not in detail
        print("OPEN", flush=True)
        if mode == "race":
            terminal.expect("审批已在其他窗口处理或已过期", 12)
        elif mode == "approve":
            # A paste establishes draft focus even if the card has been idle.
            terminal.press("\x1b[200~a\x1b[201~\t")
            terminal.press("a")
            terminal.key("\r", "已允许这一次")
        else:
            raise ValueError(mode)
        print("DONE", flush=True)
    finally:
        terminal.terminate()
        os.close(terminal.master)


if __name__ == "__main__":
    main()
