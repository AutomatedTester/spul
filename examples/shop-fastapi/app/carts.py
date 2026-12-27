"""Changing a cart, and making an order of it."""

from sqlmodel import Session, select

from app import pricing
from app.jobs import send_receipt
from app.models import Card, Cart, Customer, Discount, Order, OrderItem
from app.refusals import Refused
from app.schemas import Delivery


def get_cart(session: Session, cart_id: int) -> Cart:
    cart = session.get(Cart, cart_id)
    if not cart:
        raise Refused(404, "unknown_cart")
    return cart


def open_cart(session: Session, cart_id: int) -> Cart:
    """A cart to change. Until the transaction ends no other request changes
    it or pays for it, and one that is paid for stays as it is."""
    cart = session.get(Cart, cart_id, with_for_update=True)
    if not cart:
        raise Refused(404, "unknown_cart")
    placed = session.exec(select(Order.number).where(Order.cart_id == cart.id)).first()
    if placed:
        raise Refused(409, "cart_closed", order=placed)
    return cart


def discount_of(session: Session, cart: Cart, code: str | None) -> Discount | None:
    """What a code takes off the cart, or a refusal that says why it does not."""
    if not code:
        return None
    tiers = session.exec(select(Discount).where(Discount.code == code)).all()
    return pricing.best_discount(code, tiers, pricing.subtotal_of(cart.items))


def place_order(session: Session, cart: Cart, customer: Customer, card_id: int, delivery: Delivery) -> Order:
    assert cart.id is not None and customer.id is not None
    if not cart.items:
        raise Refused(409, "cart_empty")
    card = session.exec(select(Card).where(Card.id == card_id, Card.customer_id == customer.id)).first()
    if not card:
        raise Refused(422, "unknown_card")
    if card.expired:
        declined = {"brand": card.brand, "last4": card.last4, "expiry": card.expiry}
        raise Refused(402, "card_expired", card=declined)
    try:
        discount = discount_of(session, cart, cart.code)
    except Refused:
        # The cart said so, and showed the total without it.
        discount = None
    quote = pricing.quote(cart.items, discount)
    order = Order(
        cart_id=cart.id,
        customer_id=customer.id,
        **delivery.model_dump(),
        card_brand=card.brand,
        card_last4=card.last4,
        subtotal_cents=quote.subtotal_cents,
        tax_cents=quote.tax_cents,
        total_cents=quote.total_cents,
        items=[
            OrderItem(sku=line.sku, name=line.name, unit_cents=line.unit_cents, quantity=line.quantity)
            for line in quote.lines
        ],
    )
    if quote.discount:
        order.discount_code = quote.discount.code
        order.discount_percent = quote.discount.percent
        order.discount_cents = quote.discount.cents
    session.add(order)
    session.flush()
    # In the order's own transaction: there is a job if, and only if, there is an order.
    connection = session.connection().connection.driver_connection
    send_receipt.configure(connection=connection).defer(number=order.number)
    return order
