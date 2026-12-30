"""Mean helpers."""


def mean(values: list[float]) -> float:
    """Return the arithmetic mean of values."""
    if not values:
        raise ValueError("empty values")
    return sum(values) / len(values)
