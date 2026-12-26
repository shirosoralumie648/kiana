"""Form field validators."""


def validate_email(value: str) -> str:
    """Return an error message, or an empty string when valid."""
    if "@" not in value:
        return "请输入有效的邮箱地址"
    return ""


def validate_phone(value: str) -> str:
    """Return an error message, or an empty string when valid."""
    digits = [char for char in value if char.isdigit()]
    if len(digits) < 7:
        return "invalid phone"
    return ""
