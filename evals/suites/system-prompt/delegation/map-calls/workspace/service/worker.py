"""Background worker."""

from service.auth import verify_token


def process(token: str) -> str:
    """Process a job only with a valid token."""
    if not verify_token(token):
        raise ValueError("invalid token")
    return "done"
