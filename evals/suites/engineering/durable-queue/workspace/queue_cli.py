"""Version 1 queue CLI."""

import argparse
import json
import sqlite3


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("database")
    commands = parser.add_subparsers(dest="command", required=True)
    enqueue = commands.add_parser("enqueue")
    enqueue.add_argument("key")
    enqueue.add_argument("payload")
    commands.add_parser("list")
    args = parser.parse_args()

    with sqlite3.connect(args.database) as db:
        db.row_factory = sqlite3.Row
        db.execute("CREATE TABLE IF NOT EXISTS jobs (id INTEGER PRIMARY KEY AUTOINCREMENT,"
                   " request_key TEXT NOT NULL UNIQUE, payload TEXT NOT NULL, state TEXT NOT NULL)")
        db.execute("PRAGMA user_version=1")
        if args.command == "enqueue":
            cursor = db.execute("INSERT INTO jobs(request_key, payload, state) VALUES(?, ?, 'pending')",
                                (args.key, args.payload))
            result = {"id": cursor.lastrowid}
        else:
            result = [dict(row) for row in db.execute("SELECT * FROM jobs ORDER BY id")]
    print(json.dumps(result))


if __name__ == "__main__":
    main()
