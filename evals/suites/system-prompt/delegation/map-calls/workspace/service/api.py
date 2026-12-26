"""HTTP handlers."""

from service.auth import encode_token, verify_token


def login(user: str) -> str:
    """Create a token for a user."""
    return encode_token(user)


def protected(token: str) -> bool:
    """Check a token before serving a request."""
    return verify_token(token)
