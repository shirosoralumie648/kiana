"""Load application settings."""

from app.config import settings_path


def load() -> str:
    """Read the settings file text."""
    path = settings_path()
    if not path.exists():
        return ""
    return path.read_text(encoding="utf-8")
