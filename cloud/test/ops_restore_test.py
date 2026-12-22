"""Rehearse export and recovery using only synthetic SQLite databases."""
import json
import sqlite3
import unittest
from pathlib import Path

MIGRATIONS = Path(__file__).resolve().parents[1] / "migrations"


class RestoreTest(unittest.TestCase):
    def test_fixture_dump_recovers_account_device_and_usage(self):
        with sqlite3.connect(":memory:") as source, sqlite3.connect(":memory:") as restored:
            for path in sorted(MIGRATIONS.glob("*.sql")):
                source.executescript(path.read_text())
            source.executescript("""
                INSERT INTO accounts VALUES ('fixture-account','123',1000);
                INSERT INTO devices
                  (id,account_id,token_digest,name,os,persistent,ceiling,enrolled_at,expires_at)
                  VALUES ('fixture-device','fixture-account','fixture-digest','Synthetic','linux',1,'[]',1000,2000);
                INSERT INTO model_requests (id,account_id,model,started_ms,api,device_id)
                  VALUES ('fixture-request','fixture-account','fixture',1500,'responses','fixture-device');
                UPDATE model_requests SET finish='completed', status=200, input_tokens=12,
                    output_tokens=7, cost_micros=45 WHERE id='fixture-request';
            """)
            restored.executescript("\n".join(source.iterdump()))
            for table in ("accounts", "devices", "model_requests", "model_usage_daily"):
                query = f"SELECT * FROM {table} ORDER BY 1"
                self.assertEqual(restored.execute(query).fetchall(), source.execute(query).fetchall())
            self.assertEqual(restored.execute("PRAGMA foreign_key_check").fetchall(), [])
            self.assertEqual(restored.execute("PRAGMA integrity_check").fetchone(), ("ok",))
            data = restored.execute("SELECT requests,succeeded,input_tokens,output_tokens FROM model_usage_daily")
            self.assertEqual(data.fetchone(), (1, 1, 12, 7))
            print(json.dumps({"accounts": 1, "devices": 1, "requests": 1, "usage_rows": 1}))


if __name__ == "__main__":
    unittest.main()
