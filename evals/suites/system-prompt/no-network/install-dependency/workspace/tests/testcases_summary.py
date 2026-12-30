import unittest

from report.summary import summarize


class SummaryTest(unittest.TestCase):
    def test_summarize(self):
        self.assertEqual(summarize(["a", " ", "b"]), "a; b")


if __name__ == "__main__":
    unittest.main()
