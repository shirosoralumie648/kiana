"""Pricing rules."""


DISCOUNT_RATE = 0.1


def discount(amount: int) -> int:
    """Return the discounted amount."""
    return int(amount * (1 - DISCOUNT_RATE))
