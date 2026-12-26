"""Small line-oriented text helpers."""


def indent(text: str, prefix: str = "  ") -> str:
    """Prefix every non-empty line with prefix."""
    return "\n".join(prefix + line if line else line for line in text.splitlines())


def wrap(text: str, width: int = 40) -> str:
    """Split text into lines no longer than width on spaces."""
    words = text.split()
    lines: list[str] = []
    current = ""
    for word in words:
        if not current:
            current = word
        elif len(current) + 1 + len(word) <= width:
            current = f"{current} {word}"
        else:
            lines.append(current)
            current = word
    if current:
        lines.append(current)
    return "\n".join(lines)
