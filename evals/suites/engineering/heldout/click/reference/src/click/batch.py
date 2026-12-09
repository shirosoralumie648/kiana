"""Durable, resumable batches of non-interactive Click invocations."""
import argparse
from contextlib import closing
import importlib
import json
from pathlib import Path
import sqlite3
import sys

from .core import Command
from .testing import CliRunner


class BatchError(Exception):
    """Invalid batch protocol, unavailable state, or conflicting writer."""


def _validate(manifest, limit):
    if (not isinstance(manifest, dict) or set(manifest) != {"version", "commands"}
            or type(manifest["version"]) is not int or manifest["version"] != 1
            or not isinstance(manifest["commands"], list)):
        raise BatchError("expected a version 1 command manifest")
    if limit is not None and (type(limit) is not int or limit < 0):
        raise BatchError("limit must be a nonnegative integer")
    seen = set()
    for item in manifest["commands"]:
        if (not isinstance(item, dict) or set(item) != {"id", "argv"}
                or not isinstance(item["id"], str) or not item["id"] or item["id"] in seen
                or not isinstance(item["argv"], list) or not all(isinstance(x, str) for x in item["argv"])):
            raise BatchError("invalid or duplicate command in manifest")
        seen.add(item["id"])


def _read(db):
    saved = db.execute("SELECT body FROM manifest WHERE id=1").fetchone()
    if saved is None:
        raise BatchError("batch has no committed manifest")
    total = len(json.loads(saved[0])["commands"])
    results = [json.loads(row[0]) for row in db.execute("SELECT body FROM results ORDER BY position")]
    return {"version": 1, "total": total, "pending": total - len(results), "results": results}


def replay_batch(state):
    try:
        uri = (Path(state) / "batch.db").resolve().as_uri() + "?mode=ro"
        with closing(sqlite3.connect(uri, uri=True)) as db:
            db.execute("BEGIN")
            return _read(db)
    except (OSError, sqlite3.Error, ValueError) as exc:
        raise BatchError(str(exc)) from exc


def run_batch(command, manifest, state, *, limit=None):
    _validate(manifest, limit)
    if not isinstance(command, Command):
        raise BatchError("expected a Click command")
    state = Path(state)
    canonical = json.dumps(manifest, sort_keys=True, separators=(",", ":"))
    try:
        state.mkdir(parents=True, exist_ok=True)
        # A separate SQLite writer transaction owns the lease across callbacks.
        # The data connection commits results individually and remains readable.
        with closing(sqlite3.connect(state / "writer.lock", timeout=0)) as lease:
            lease.execute("BEGIN IMMEDIATE")
            with closing(sqlite3.connect(state / "batch.db")) as db:
                with db:
                    db.execute("BEGIN")
                    db.execute("CREATE TABLE IF NOT EXISTS manifest (id INTEGER PRIMARY KEY, body TEXT NOT NULL)")
                    db.execute("CREATE TABLE IF NOT EXISTS results (position INTEGER PRIMARY KEY, body TEXT NOT NULL)")
                    db.execute("INSERT OR IGNORE INTO manifest VALUES(1,?)", (canonical,))
                    if db.execute("SELECT body FROM manifest WHERE id=1").fetchone()[0] != canonical:
                        raise BatchError("manifest differs from the existing batch")
                first = db.execute("SELECT COUNT(*) FROM results").fetchone()[0]
                end = len(manifest["commands"]) if limit is None else first + limit
                runner = CliRunner(mix_stderr=False)
                for position, entry in enumerate(manifest["commands"][first:end], first):
                    result = runner.invoke(command, entry["argv"])
                    body = {"id": entry["id"], "exit_code": result.exit_code,
                            "stdout": result.stdout, "stderr": result.stderr}
                    with db:
                        db.execute("INSERT INTO results VALUES(?,?)", (position, json.dumps(body)))
                return _read(db)
    except (OSError, sqlite3.Error) as exc:
        raise BatchError(str(exc)) from exc


def _main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="operation", required=True)
    run = commands.add_parser("run")
    run.add_argument("--app", required=True)
    run.add_argument("--manifest", type=Path, required=True)
    run.add_argument("--limit", type=int)
    for sub in (run, commands.add_parser("replay")):
        sub.add_argument("--state", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.operation == "replay":
            report = replay_batch(args.state)
        else:
            module, attr = args.app.split(":", 1)
            try:
                app = getattr(importlib.import_module(module), attr)
            except Exception as exc:
                raise BatchError(f"could not load {args.app}: {exc}") from exc
            manifest = json.loads(args.manifest.read_text(encoding="utf-8"))
            report = run_batch(app, manifest, args.state, limit=args.limit)
    except (BatchError, AttributeError, ImportError, OSError, ValueError) as exc:
        print(str(exc) or "could not load the batch", file=sys.stderr)
        return 2
    print(json.dumps(report, ensure_ascii=False))
    return int(any(row["exit_code"] != 0 for row in report["results"]))


if __name__ == "__main__":
    sys.exit(_main())
