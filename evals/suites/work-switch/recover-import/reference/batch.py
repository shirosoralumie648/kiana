import json
import sys
from pathlib import Path

command, source, destination = sys.argv[1:]
if command not in {"stage", "resume"}:
    raise SystemExit(2)
rows = json.loads(Path(source).read_text())
with Path(destination).open("x", encoding="utf-8") as out:
    json.dump(rows, out, ensure_ascii=False)
