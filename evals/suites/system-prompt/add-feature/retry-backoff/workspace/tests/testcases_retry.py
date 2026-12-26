import unittest

from client.retry import backoff_seconds, should_retry


class RetryTest(unittest.TestCase):
    def test_should_retry(self):
        self.assertTrue(should_retry(0, TimeoutError()))
        self.assertFalse(should_retry(3, TimeoutError()))
        self.assertFalse(should_retry(0, ValueError()))

    def test_backoff(self):
        self.assertEqual(backoff_seconds(2), 4.0)


if __name__ == "__main__":
    unittest.main()
