import unittest

from tools.legacy import legacy_join


class PathsTest(unittest.TestCase):
    def test_join(self):
        self.assertEqual(legacy_join("a", "b"), "a/b")


if __name__ == "__main__":
    unittest.main()
