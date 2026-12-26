import json
import tempfile
import unittest
from pathlib import Path

from migrate.apply import apply_batch


class ApplyTest(unittest.TestCase):
    def test_append(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "migrated.json"
            target.write_text(json.dumps([{"id": "old", "value": 1}]), encoding="utf-8")
            source = root / "batch.jsonl"
            source.write_text('{"id": "new", "value": 2}\n', encoding="utf-8")
            apply_batch(source, target)
            self.assertEqual(
                json.loads(target.read_text(encoding="utf-8")),
                [{"id": "old", "value": 1}, {"id": "new", "value": 2}],
            )


if __name__ == "__main__":
    unittest.main()
