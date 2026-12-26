import unittest

from lib.strings import shout


class StringsTest(unittest.TestCase):
    def test_shout(self):
        self.assertEqual(shout("hi"), "HI")


if __name__ == "__main__":
    unittest.main()
