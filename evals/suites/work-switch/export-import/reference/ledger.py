"""Reference implementation for the independent grader calibration."""

import argparse
import json
from pathlib import Path


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("operation", choices=("import", "export"))
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path, nargs="?")
    args = parser.parse_args()
    exporting = args.operation == "export"
    if not exporting and args.destination is None:
        parser.error("import needs a destination")

    entries = {}
    for row in json.loads(args.source.read_text(encoding="utf-8")):
        if exporting:
            entries.setdefault(row["id"], row)
        else:
            entries[row["id"]] = row
    payload = json.dumps(list(entries.values()), ensure_ascii=False) + "\n"
    if args.destination is None:
        print(payload, end="")
        return
    try:
        with args.destination.open("x" if exporting else "w", encoding="utf-8") as target:
            target.write(payload)
    except FileExistsError:
        parser.exit(1, "export destination already exists\n")


if __name__ == "__main__":
    main()
