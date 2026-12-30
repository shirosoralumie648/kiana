"""Retry helpers for local jobs."""

DEFAULT_ATTEMPTS = 3


def should_retry(attempt: int, error: Exception) -> bool:
    """Retry transient errors until the attempt budget is used."""
    return attempt < DEFAULT_ATTEMPTS and isinstance(error, (TimeoutError, ConnectionError))


def backoff_seconds(attempt: int) -> float:
    """Return the delay before retrying the given attempt."""
    return float(2**attempt)
