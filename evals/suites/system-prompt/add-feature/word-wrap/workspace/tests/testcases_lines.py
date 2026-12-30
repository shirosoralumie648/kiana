import unittest

from textutil.lines import indent, wrap


class LinesTest(unittest.TestCase):
    def test_indent(self):
        self.assertEqual(indent("a\n\nb"), "  a\n\n  b")

    def test_wrap(self):
        self.assertEqual(wrap("one two three", 7), "one two\nthree")


if __name__ == "__main__":
    unittest.main()
