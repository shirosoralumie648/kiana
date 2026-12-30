"""Slug helpers."""


def slugify(value: str) -> str:
    """Turn a title into a lowercase hyphenated slug."""
    return "-".join(value.strip().lower().split())
