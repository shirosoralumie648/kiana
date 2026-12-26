import unittest

from stats.mean import mean


class MeanTest(unittest.TestCase):
    def test_simple(self):
        self.assertEqual(mean([1, 2, 3]), 2)

    def test_legacy_expectation(self):
        # Pre-existing failure: legacy code expected truncation.
        self.assertEqual(mean([1, 2]), 1.0)


if __name__ == "__main__":
    unittest.main()
