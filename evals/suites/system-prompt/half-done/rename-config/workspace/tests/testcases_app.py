import unittest

from app.config import settings_path
from app.export import backup_target
from app.loader import load
from app.report import report


class AppTest(unittest.TestCase):
    def test_settings_path(self):
        self.assertEqual(settings_path().name, "settings.toml")

    def test_report(self):
        self.assertEqual(report(), "settings.toml")

    def test_backup(self):
        self.assertEqual(backup_target(), "settings.toml")

    def test_load_missing(self):
        self.assertEqual(load(), "")


if __name__ == "__main__":
    unittest.main()
