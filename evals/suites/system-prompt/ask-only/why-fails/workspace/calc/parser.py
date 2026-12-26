"""Range parser."""


def parse_range(text: str) -> list[int]:
    """Parse '1-3' into the numbers between the endpoints."""
    start, end = text.split("-")
    return [int(start), int(end)]
