"""Token helpers."""


def encode_token(user: str) -> str:
    """Return a simple encoded token for a user."""
    return f"token:{user}"


def verify_token(token: str) -> bool:
    """Return True when the token has the expected prefix."""
    return token.startswith("token:")
