"""Order creation."""

from shop.cart import add_item
from shop.pricing import discount


def create_order(items: list[dict]) -> dict:
    """Create an order from items."""
    cart: list[dict] = []
    for item in items:
        add_item(cart, item)
    return {"items": cart, "total": discount(sum(item["price"] for item in cart))}
