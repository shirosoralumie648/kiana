"""Form submission handlers."""

from form.validators import validate_email, validate_phone


def submit(email: str, phone: str) -> list[str]:
    """Return validation errors for a submission."""
    errors = []
    for message in (validate_email(email), validate_phone(phone)):
        if message:
            errors.append(message)
    return errors
