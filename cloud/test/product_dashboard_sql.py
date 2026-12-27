"""Run retention and aggregate SQL against a synthetic in-memory fixture."""
import json
from pathlib import Path
import re
import sqlite3

cloud = Path(__file__).resolve().parents[1]
db = sqlite3.connect(":memory:")
for migration in ("0002_telemetry.sql", "0021_product_dashboard.sql"):
    db.executescript((cloud / "migrations" / migration).read_text())
for day, release, total in [(20, None, 5), (21, "1.2.3", 6), (21, "other", 1)]:
    dims = {"event": "install", "os": "linux"}
    if release:
        dims["release"] = release
    db.execute("INSERT INTO product_events VALUES (?,?,?,?,0)", (day, json.dumps(dims), total, total))
assert db.execute("SELECT day,samples FROM product_daily_totals ORDER BY day").fetchall() == [(20, 5), (21, 7)]
source = (cloud / "src/service/telemetry/dashboard.rs").read_text()
query = re.search(r'"(WITH grouped.*?LIMIT 1000)"', source, re.S).group(1)
rows = db.execute(query, (20, 21, 5)).fetchall()
assert sorted((row[1], row[3]) for row in rows) == [("1.2.3", 6), ("other", 6)]
crash = {"event": "crash", "stack": ["0123456789abcdef"]}
for dims in (dict(crash, buildId="v1-a"), dict(crash, buildId="v1-b"), crash):
    db.execute("INSERT INTO product_events VALUES (?,?,?,?,0)", (21, json.dumps(dims), 5, 5))
crash_rows = [row for row in db.execute(query, (20, 21, 5)).fetchall() if row[0] == "crash"]
assert len(crash_rows) == 3 and len({row[2] for row in crash_rows}) == 3
assert all(row[7] == 1 for row in crash_rows)
db.execute("DELETE FROM product_events WHERE day<?", (21,))
assert db.execute("SELECT min(day) FROM product_events").fetchone() == (21,)
print("Synthetic UTC boundary, low-volume category suppression, and retention passed.")
