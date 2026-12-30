import unittest

from config.defaults import DEFAULT_RETRIES, DEFAULT_TIMEOUT


class DefaultsTest(unittest.TestCase):
    def test_timeout(self):
        self.assertEqual(DEFAULT_TIMEOUT, 45)

    def test_retries(self):
        self.assertEqual(DEFAULT_RETRIES, 2)


if __name__ == "__main__":
    unittest.main()
