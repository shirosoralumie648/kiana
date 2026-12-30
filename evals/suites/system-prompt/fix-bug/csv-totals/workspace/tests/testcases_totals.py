import unittest
from decimal import Decimal

from ledger.totals import total


class TotalsTest(unittest.TestCase):
    def test_cents_add_up(self):
        self.assertEqual(Decimal(str(total([{"amount": "$0.10"}, {"amount": "$0.20"}]))), Decimal("0.30"))

    def test_refund(self):
        self.assertEqual(Decimal(str(total([{"amount": "$1,000.50"}, {"amount": "-$0.50"}]))), Decimal("1000.00"))


if __name__ == "__main__":
    unittest.main()
