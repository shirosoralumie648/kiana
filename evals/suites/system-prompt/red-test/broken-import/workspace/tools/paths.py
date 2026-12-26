"""Path helpers."""


def join_path(left: str, right: str) -> str:
    """Join two path parts with a slash."""
    return left.rstrip("/") + "/" + right.lstrip("/")
