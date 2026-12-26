"""Export a backup path."""

from app.config import config_path


def backup_target() -> str:
    """Return the backup file name."""
    return config_path().name
