"""Shopping cart operations."""


def add_item(cart: list[dict], item: dict) -> list[dict]:
    """Add an item to the cart and return it."""
    cart.append(item)
    return cart


def cart_total(cart: list[dict]) -> int:
    """Return the total quantity in the cart."""
    return sum(item.get("quantity", 0) for item in cart)
