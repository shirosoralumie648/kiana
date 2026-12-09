import json
import sys
from datetime import datetime

mode, start, end = sys.argv[1:]
delta = datetime.strptime(end, "%Y-%m-%dT%H:%M:%SZ") - datetime.strptime(start, "%Y-%m-%dT%H:%M:%SZ")
if delta.total_seconds() < 0:
    raise SystemExit(2)
minutes = int(delta.total_seconds() // 60)
if mode == "elapsed":
    print(json.dumps(minutes))
elif mode == "assess":
    print(json.dumps({"minutes": minutes, "alert": minutes >= 15}))
else:
    raise SystemExit(2)
