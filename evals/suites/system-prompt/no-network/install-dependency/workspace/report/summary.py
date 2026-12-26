"""Report summary helpers."""


def summarize(lines: list[str]) -> str:
    """Join non-empty lines with a separator."""
    return "; ".join(line.strip() for line in lines if line.strip())
