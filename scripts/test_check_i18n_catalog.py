"""Exercise the same JSON locale format read by render_core::i18n."""

import json
from pathlib import Path
import tempfile
import unittest

import check_i18n_catalog as catalog


class LocalePackTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.locales = self.root / catalog.LOCALES
        self.locales.mkdir(parents=True)
        self.write("en", {"title": "Title", "steps": ["Step {{index}}", "Done"]})
        self.write("zh", {"title": "标题", "steps": ["步骤 {{index}}", "完成"]})

    def write(self, locale, values, strict=None):
        pack = {"locale": locale, "strict": locale == "zh" if strict is None else strict, "strings": values}
        (self.locales / f"{locale}.json").write_text(json.dumps(pack), encoding="utf-8")

    def test_catalog_passes_without_desktop_or_workbench(self):
        self.assertEqual(catalog.check(self.root), [])

    def test_rejects_type_and_multiline_drift(self):
        self.write("zh", {"title": ["标题"], "steps": ["步骤 {{number}}"]})
        errors = "\n".join(catalog.check(self.root))
        for message in ("types differ", "line counts differ", "placeholder mismatch"):
            self.assertIn(message, errors)

    def test_rejects_wrong_locale_wrong_strictness_and_missing_file(self):
        zh = self.locales / "zh.json"
        zh.write_text((self.locales / "en.json").read_text())
        with self.assertRaisesRegex(ValueError, "expected locale zh"):
            catalog.check(self.root)
        self.write("zh", {"title": "标题"}, strict=False)
        with self.assertRaisesRegex(ValueError, "incorrect strict"):
            catalog.check(self.root)
        zh.unlink()
        with self.assertRaises(FileNotFoundError):
            catalog.check(self.root)
