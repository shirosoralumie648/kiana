"""Repeat the mistakes that used to reach CI and check that each one is caught."""

import json
from pathlib import Path
import shutil
import tempfile
import unittest

import check_settings_lists as lists


class SettingsLists(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        for name in (lists.REGISTRY, lists.REGISTRY_TEST, lists.SNAPSHOT, lists.SCHEMA, lists.SCHEMA_GOLDEN):
            target = self.root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(lists.ROOT / name, target)

    def source(self, text):
        path = self.root / "crates/kiana-tools/src/lib.rs"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def errors(self):
        return "\n".join(lists.check(self.root))

    def test_clean_copy_passes(self):
        self.assertEqual(self.errors(), "")

    def test_unregistered_variable_is_named_with_its_file(self):
        self.source('fn f() { std::env::var("KIANA_BRAND_NEW_SWITCH").ok(); }')
        self.assertIn("KIANA_BRAND_NEW_SWITCH 没有登记（出现在 crates/kiana-tools/src/lib.rs）", self.errors())

    def test_raw_strings_count_but_comments_and_test_names_do_not(self):
        self.source('// "KIANA_COMMENT_ONLY"\n/* "KIANA_BLOCK" */\nconst A: &str = r#"x KIANA_RAW_NAME y"#;\n'
                    'const B: &str = "KIANA_TEST_HELPER";\nconst C: char = \'"\'; // "KIANA_AFTER_QUOTE"\n')
        found = self.errors()
        self.assertIn("KIANA_RAW_NAME", found)
        for name in ("KIANA_COMMENT_ONLY", "KIANA_BLOCK", "KIANA_TEST_HELPER", "KIANA_AFTER_QUOTE"):
            self.assertNotIn(name, found)

    def test_registered_public_variable_must_be_in_the_snapshot(self):
        path = self.root / lists.SNAPSHOT
        lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
        gone = next(line for line in lines if line.startswith("KIANA_"))
        path.write_text("".join(line for line in lines if line != gone), encoding="utf-8")
        self.assertIn(f"{gone.split()[0]} 已登记，但", self.errors())

    def test_both_schema_copies_must_match(self):
        path = self.root / lists.SCHEMA
        schema = json.loads(path.read_text(encoding="utf-8"))
        name = sorted(schema["properties"])[0]
        schema["properties"][name]["default"] = "changed"
        path.write_text(json.dumps(schema), encoding="utf-8")
        self.assertIn(f"不一致（{name}）", self.errors())
        schema["properties"][name].pop("default")
        del schema["properties"]["ui"]["properties"]["resumeInterrupted"]
        self.assertIn("ui.resumeInterrupted", lists.changed_settings(schema, json.loads((self.root / lists.SCHEMA_GOLDEN).read_text(encoding="utf-8"))))


if __name__ == "__main__":
    unittest.main()
