"""Build a short report."""

from app.config import config_path


def report() -> str:
    """Return the settings location."""
    return str(config_path())
