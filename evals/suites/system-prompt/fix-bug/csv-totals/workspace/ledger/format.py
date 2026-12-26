"""Display helpers for invoice amounts."""


def format_money(value: float) -> str:
    """Format a number with a dollar sign and two decimals."""
    return f"${value:.2f}"
