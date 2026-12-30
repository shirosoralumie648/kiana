import unittest

from pipeline.parse import parse_expr


class ParseTest(unittest.TestCase):
    def test_simple(self):
        self.assertEqual(parse_expr("a(b)c"), ["a", ["b"], "c"])

    def test_nested(self):
        self.assertEqual(parse_expr("a(b(c)d)e"), ["a", ["b", ["c"], "d"], "e"])

    def test_unbalanced(self):
        with self.assertRaises(ValueError):
            parse_expr("a(b")


if __name__ == "__main__":
    unittest.main()
