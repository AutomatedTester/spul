from django.db import transaction

from basket.models import Basket

from .models import Order, OrderItem
from .tasks import send_receipt


class CardExpired(Exception):
    pass


class NothingToBuy(Exception):
    pass


class TotalChanged(Exception):
    """The basket no longer comes to what the customer was shown."""


@transaction.atomic
def place_order(basket, customer, card, delivery, total):
    """Pays ``total`` for a basket. Paying again, from another tab or by a second
    press of the button, gives the order there is."""
    basket = Basket.objects.select_for_update().get(pk=basket.pk)
    if placed := Order.objects.filter(basket=basket).first():
        return placed
    lines = list(basket.lines())
    if not lines:
        raise NothingToBuy
    if card.expired:
        raise CardExpired
    quote = basket.quote(lines)
    if quote.total != total:
        raise TotalChanged

    order = Order.objects.create(
        customer=customer,
        basket=basket,
        subtotal=quote.subtotal,
        discount_code=quote.discount_code,
        discount_percent=quote.discount_percent,
        discount=quote.discount,
        vat=quote.vat,
        total=quote.total,
        paid_with=str(card),
        **delivery,
    )
    OrderItem.objects.bulk_create(
        OrderItem(
            order=order,
            sku=line.product.sku,
            name=line.product.name,
            price=line.product.price,
            quantity=line.quantity,
        )
        for line in lines
    )
    send_receipt.enqueue(order.number)
    return order
