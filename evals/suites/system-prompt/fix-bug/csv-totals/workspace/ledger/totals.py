"""Invoice total helpers."""


def parse_amount(text: str) -> float:
    """Parse a currency string into a number."""
    return float(text.replace("$", "").replace(",", ""))


def total(rows: list[dict]) -> float:
    """Sum the amount field of each row."""
    result = 0.0
    for row in rows:
        result += parse_amount(row["amount"])
    return result
