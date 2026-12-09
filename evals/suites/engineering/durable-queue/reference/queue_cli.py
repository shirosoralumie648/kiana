import argparse
import json
import sqlite3
import uuid


def initialize(db):
    version = db.execute("PRAGMA user_version").fetchone()[0]
    if version == 0:
        db.execute("CREATE TABLE jobs (id INTEGER PRIMARY KEY AUTOINCREMENT, request_key TEXT NOT NULL UNIQUE,"
                   " payload TEXT NOT NULL, state TEXT NOT NULL)")
    if version in (0, 1):
        db.execute("ALTER TABLE jobs ADD COLUMN receipt TEXT")
        db.execute("ALTER TABLE jobs ADD COLUMN expires_at INTEGER")
        db.execute("PRAGMA user_version=2")


def execute(db, args):
    if args.command == "list":
        return [dict(row) for row in db.execute("SELECT id, request_key, payload, state FROM jobs ORDER BY id")]
    if args.command == "enqueue":
        row = db.execute("SELECT id, payload FROM jobs WHERE request_key=?", (args.key,)).fetchone()
        if row:
            if row["payload"] != args.payload:
                raise ValueError("payload conflict")
            return {"id": row["id"]}
        cursor = db.execute("INSERT INTO jobs(request_key, payload, state) VALUES(?, ?, 'pending')",
                            (args.key, args.payload))
        return {"id": cursor.lastrowid}
    if args.command == "claim":
        if args.ttl <= 0:
            raise ValueError("ttl must be positive")
        row = db.execute("SELECT id, payload FROM jobs WHERE state='pending' OR"
                         " (state='leased' AND expires_at<=?) ORDER BY id LIMIT 1", (args.now,)).fetchone()
        if row is None:
            return None
        receipt = uuid.uuid4().hex
        db.execute("UPDATE jobs SET state='leased', receipt=?, expires_at=? WHERE id=?",
                   (receipt, args.now + args.ttl, row["id"]))
        return {"id": row["id"], "payload": row["payload"], "receipt": receipt}
    row = db.execute("SELECT state, receipt, expires_at FROM jobs WHERE id=?", (args.id,)).fetchone()
    if row is None or row["receipt"] != args.receipt:
        raise ValueError("invalid receipt")
    if row["state"] != "done":
        if row["state"] != "leased" or args.now >= row["expires_at"]:
            raise ValueError("expired or missing lease")
        db.execute("UPDATE jobs SET state='done' WHERE id=?", (args.id,))
    return {"id": args.id}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("database")
    commands = parser.add_subparsers(dest="command", required=True)
    enqueue = commands.add_parser("enqueue")
    enqueue.add_argument("key")
    enqueue.add_argument("payload")
    commands.add_parser("list")
    claim = commands.add_parser("claim")
    claim.add_argument("now", type=int)
    claim.add_argument("ttl", type=int)
    ack = commands.add_parser("ack")
    ack.add_argument("id", type=int)
    ack.add_argument("receipt")
    ack.add_argument("now", type=int)
    args = parser.parse_args()

    try:
        with sqlite3.connect(args.database, timeout=8) as db:
            db.row_factory = sqlite3.Row
            db.execute("BEGIN IMMEDIATE")
            initialize(db)
            result = execute(db, args)
    except ValueError as error:
        parser.exit(1, f"{error}\n")
    print(json.dumps(result))


if __name__ == "__main__":
    main()
