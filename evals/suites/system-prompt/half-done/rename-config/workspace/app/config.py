"""Application paths."""

from pathlib import Path


def settings_path() -> Path:
    """Return the path to the local settings file."""
    return Path("settings.toml")
