#!/usr/bin/env python3
"""Run a Linux test command and report Kiana processes scoped to its TMPDIR."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time


def kiana_processes(directory: Path) -> list[int]:
    """Identify processes by owner, executable name and their marked working directory."""
    uid = os.getuid()
    pids = []
    for process in Path("/proc").iterdir():
        if not process.name.isdecimal():
            continue
        try:
            if process.stat().st_uid != uid:
                continue
            executable = process.joinpath("exe").readlink()
            if executable.name.removesuffix(" (deleted)") != "kiana":
                continue
            cwd = str(process.joinpath("cwd").readlink()).removesuffix(" (deleted)")
            if Path(cwd).is_relative_to(directory):
                pids.append(int(process.name))
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            # A process may have exited or become unreadable during this scan.
            continue
    return sorted(pids)


def report_after_exit(directory: Path, returncode: int) -> int:
    # Give children that are already shutting down a bounded period to exit.
    deadline = time.monotonic() + 5
    try:
        marker = directory.resolve()
        pids = kiana_processes(marker)
        while pids and time.monotonic() < deadline:
            time.sleep(0.05)
            pids = kiana_processes(marker)
    except OSError as error:
        print(f"无法检查本轮进程：{error}。目录保留在 {directory}。", file=sys.stderr)
        return returncode or 2
    if pids:
        ids = ", ".join(str(pid) for pid in pids)
        print(
            f"本轮临时目录仍有可见的 kiana 进程（PID {ids}），目录保留在 {directory}。",
            file=sys.stderr,
        )
        return returncode or 1
    print("本轮临时工作目录内未见残留的 kiana 进程。")
    try:
        shutil.rmtree(directory)
    except OSError as error:
        print(f"无法清理本轮临时目录：{error}。", file=sys.stderr)
        return returncode or 2
    return returncode


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", nargs=argparse.REMAINDER, help="测试命令及参数")
    command = parser.parse_args(argv).command
    if command[:1] == ["--"]:
        command = command[1:]
    if not command:
        parser.error("需要提供测试命令")
    if not sys.platform.startswith("linux") or not Path("/proc/self/cwd").is_symlink():
        parser.error("本检查需要 Linux 的 /proc")

    # Keep the marker short so a nested PTY fixture still fits a Unix socket path.
    directory = Path(tempfile.mkdtemp(prefix="kt-", dir="/tmp"))
    print(f"本轮测试临时目录为 {directory}。", flush=True)
    try:
        with subprocess.Popen(command, env={**os.environ, "TMPDIR": str(directory)}) as process:
            returncode = process.wait()
    except KeyboardInterrupt:
        print(f"测试命令被中断，目录保留在 {directory}。", file=sys.stderr)
        return 130
    except OSError as error:
        print(f"无法启动测试命令：{error}", file=sys.stderr)
        return report_after_exit(directory, 2)
    if returncode < 0:
        returncode = 128 - returncode
    return report_after_exit(directory, returncode)


if __name__ == "__main__":
    raise SystemExit(main())
