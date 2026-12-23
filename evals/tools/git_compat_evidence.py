"""Bounded, opt-in evidence for one local Git path."""
import argparse
import json
import os
from pathlib import Path
import re
import selectors
import subprocess
import threading
import time

MAX_COMMITS = 30
MAX_RECORDS = 3
MAX_BYTES = 6144
MAX_GIT_BYTES = 128 * 1024
TIMEOUT_SECONDS = 5


def _terminate(proc):
    if proc.poll() is not None:
        return
    try:
        proc.terminate()
    except OSError:
        pass
    try:
        proc.wait(timeout=1)
    except subprocess.TimeoutExpired:
        try:
            proc.kill()
        except OSError:
            pass
        proc.wait()


def _read_selector(stream, data, deadline, limit):
    with selectors.DefaultSelector() as selector:
        selector.register(stream, selectors.EVENT_READ)
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not selector.select(remaining):
                raise TimeoutError("local history command exceeded its time budget")
            chunk = os.read(stream.fileno(), 8192)
            if not chunk:
                return
            data += chunk
            if len(data) > limit:
                raise ValueError("local history command exceeded its byte budget")


def _read_thread(stream, data, limit):
    while len(data) <= limit:
        chunk = stream.read1(min(8192, limit + 1 - len(data)))
        if not chunk:
            break
        data.extend(chunk)


def _wait_windows(proc, data, reader, deadline, limit):
    while True:
        if len(data) > limit:
            raise ValueError("local history command exceeded its byte budget")
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("local history command exceeded its time budget")
        if proc.poll() is not None:
            reader.join(remaining)
            if reader.is_alive():
                raise TimeoutError("local history command exceeded its time budget")
            return
        try:
            proc.wait(timeout=min(0.05, remaining))
        except subprocess.TimeoutExpired:
            pass


def _wait_deadline(proc, deadline):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        if proc.poll() is None:
            raise TimeoutError("local history command exceeded its time budget")
        return
    try:
        proc.wait(timeout=remaining)
    except subprocess.TimeoutExpired:
        raise TimeoutError("local history command exceeded its time budget") from None


def _run_bounded(command, env, *, limit=MAX_GIT_BYTES, timeout=TIMEOUT_SECONDS):
    proc = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env)
    deadline = time.monotonic() + timeout
    data = bytearray()
    reader = None
    try:
        if os.name == "nt":
            reader = threading.Thread(target=_read_thread, args=(proc.stdout, data, limit),
                                      daemon=True)
            reader.start()
            _wait_windows(proc, data, reader, deadline, limit)
        else:
            _read_selector(proc.stdout, data, deadline, limit)
            _wait_deadline(proc, deadline)
        if len(data) > limit:
            raise ValueError("local history command exceeded its byte budget")
        if proc.returncode:
            raise ValueError("local history command could not be verified")
        return bytes(data)
    finally:
        if proc.poll() is None:
            _terminate(proc)
        if reader is not None:
            reader.join(1)
        if proc.stdout is not None:
            proc.stdout.close()


def git(root, *args):
    env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
    env.update(GIT_OPTIONAL_LOCKS="0", GIT_TERMINAL_PROMPT="0", GIT_NO_LAZY_FETCH="1")
    command = ["git", "--no-pager", "-c", "core.hooksPath=/dev/null", "-c", "protocol.allow=never",
               "-C", str(root), *args]
    return _run_bounded(command, env)



def summarize(root, name, term):
    root = root.resolve(strict=True)
    candidate = (root / name).resolve(strict=True)
    if not candidate.is_file() or not candidate.is_relative_to(root):
        raise ValueError("choose a readable file inside the current repository")
    if Path(git(root, "rev-parse", "--show-toplevel").decode().strip()) != root:
        raise ValueError("use the current repository root")
    if not term or len(term.encode()) > 80 or "\n" in term:
        raise ValueError("supply a short literal to find in the changed source")
    relative = candidate.relative_to(root).as_posix()
    shallow = git(root, "rev-parse", "--is-shallow-repository").strip() == b"true"
    metadata = git(root, "--literal-pathspecs", "log", "--follow", "--no-ext-diff",
                   "-M", "--max-count=" + str(MAX_COMMITS), "--format=%H", "--name-status",
                   "HEAD", "--", relative).decode(errors="replace")
    records = []
    path = relative
    newest_reference = None
    chunks = re.split(r"(?m)^([0-9a-f]{40,64})$", metadata)
    for i in range(1, len(chunks), 2):
        commit, files = chunks[i:i + 2]
        predecessor = path
        for row in files.splitlines():
            parts = row.split("\t")
            if len(parts) == 3 and parts[0].startswith("R") and parts[2] == path:
                predecessor = parts[1]
                break
        paths = [path] if predecessor == path else [predecessor, path]
        subject = git(root, "show", "--no-patch", "--format=%s", commit).decode(errors="replace").strip()[:240]
        patch = git(root, "--literal-pathspecs", "show", "--no-color", "--no-show-signature",
                    "--no-ext-diff", "--no-textconv", "--format=", "-M", commit, "--", *paths)
        matching = [
            line[:240] for line in patch.decode(errors="replace").splitlines()
            if line.startswith(("+", "-")) and not line.startswith(("+++", "---")) and term in line
        ][:3]
        link = None
        body = git(root, "show", "--no-patch", "--format=%b", commit).decode(errors="replace")
        if reference := re.search(r"(?m)^This reverts commit ([0-9a-f]{40,64})\.$", body):
            link = reference.group(1)
        if matching or predecessor != path or commit == newest_reference:
            record = {"commit": commit, "path": path, "subject": subject, "snippet": matching,
                      "selected_for": ("explicit_reference" if commit == newest_reference else
                                       "rename_lineage" if predecessor != path else "literal_change")}
            if predecessor != path:
                record["renamed_from"] = predecessor
            if link:
                record["reverts"] = link
                newest_reference = link
            records.append(record)
        path = predecessor
        if len(records) >= MAX_RECORDS:
            break
    result = {"path": relative, "records": records,
              "history_complete": False, "shallow": shallow,
              "current_requirement": "unknown; verify current tests"}
    if len(json.dumps(result, ensure_ascii=False).encode()) > MAX_BYTES:
        raise ValueError("evidence budget exceeded")
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("path")
    parser.add_argument("literal")
    args = parser.parse_args()
    print(json.dumps(summarize(args.root, args.path, args.literal), ensure_ascii=False, indent=2))
