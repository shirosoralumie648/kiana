import json
from pathlib import Path
import sys


def main(command, source):
    row = json.loads(Path(source).read_text())
    if command == "digest":
        result = sorted(row)
    else:
        fields = json.loads(Path("schema.json").read_text())["fields"]
        if command == "check":
            result = all(key in row for key in fields)
        elif command == "render":
            try:
                result = [row[key] for key in fields]
            except KeyError:
                return 1
        else:
            return 1
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(*sys.argv[1:]))
