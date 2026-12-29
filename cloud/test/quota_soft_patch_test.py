"""Exercise the exact quota soft update SQL extracted from the Worker source."""
import sqlite3
import unittest
from pathlib import Path

CLOUD = Path(__file__).resolve().parents[1]
QUOTA = CLOUD / "src" / "service" / "quota.rs"


def sql_of(start, function):
    source = QUOTA.read_text()
    index = source.index(start, source.index(function))
    begin = source.rfind('"', 0, index)
    end = source.index('"', index)
    return source[begin + 1:end]


PATCH_SQL = sql_of("INSERT INTO model_quota_soft VALUES(?,?,?,?,?)", "pub(super) async fn patch_soft")
PUT_SQL = sql_of("INSERT INTO model_quota_soft VALUES(?,?,?,?,?)", "pub(super) async fn update_soft")


def database():
    db = sqlite3.connect(":memory:")
    db.execute(
        "CREATE TABLE model_quota_soft (account_id TEXT PRIMARY KEY, unit TEXT NOT NULL, "
        "five_hour INTEGER, weekly INTEGER, monthly INTEGER)"
    )
    return db


def patch(db, unit, **fields):
    names = ("fiveHour", "weekly", "monthly")
    values = [fields.get(name) for name in names]
    present = [int(name in fields) for name in names]
    db.execute(PATCH_SQL, ("account-a", unit, *values, *present))


class QuotaSoftPatch(unittest.TestCase):
    def test_omitted_fields_survive_first_load_and_interleaved_updates(self):
        db = database()
        db.execute(
            "INSERT INTO model_quota_soft VALUES(?,?,?,?,?)",
            ("account-a", "requests", 4, 90, 200),
        )
        # A first page load can expose only weekly while the stored monthly cap remains hidden.
        patch(db, "requests", weekly=80)
        self.assertEqual(
            db.execute("SELECT five_hour,weekly,monthly FROM model_quota_soft").fetchone(),
            (4, 80, 200),
        )
        # Independent partial writes compose without a read-modify-write window.
        patch(db, "requests", weekly=70)
        patch(db, "requests", monthly=150)
        self.assertEqual(
            db.execute("SELECT five_hour,weekly,monthly FROM model_quota_soft").fetchone(),
            (4, 70, 150),
        )

    def test_explicit_null_clears_one_field_and_full_put_still_replaces_the_row(self):
        db = database()
        db.execute(
            "INSERT INTO model_quota_soft VALUES(?,?,?,?,?)",
            ("account-a", "requests", 4, 70, 150),
        )
        patch(db, "requests", monthly=None)
        self.assertEqual(
            db.execute("SELECT five_hour,weekly,monthly FROM model_quota_soft").fetchone(),
            (4, 70, None),
        )
        db.execute(PUT_SQL, ("account-a", "requests", None, 60, None))
        self.assertEqual(
            db.execute("SELECT five_hour,weekly,monthly FROM model_quota_soft").fetchone(),
            (None, 60, None),
        )

    def test_changing_units_does_not_reinterpret_omitted_old_values(self):
        db = database()
        db.execute(
            "INSERT INTO model_quota_soft VALUES(?,?,?,?,?)",
            ("account-a", "requests", 4, 70, 150),
        )
        patch(db, "cost_micros", weekly=80)
        self.assertEqual(
            db.execute("SELECT unit,five_hour,weekly,monthly FROM model_quota_soft").fetchone(),
            ("cost_micros", None, 80, None),
        )


if __name__ == "__main__":
    unittest.main()
