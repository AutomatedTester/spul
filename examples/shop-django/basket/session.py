"""The basket of a browser, whose session holds its id."""

from .models import Basket, BasketPaid

KEY = "basket"


def latest_basket(request):
    """The basket the browser filled last, paid for or not."""
    if id := request.session.get(KEY):
        return Basket.objects.select_related("order").filter(pk=id).first()


def current_basket(request):
    """What the browser is buying. A basket ends when it is paid for."""
    basket = latest_basket(request)
    if basket and not hasattr(basket, "order"):
        return basket


def start_basket(request):
    basket = Basket.objects.create()
    request.session[KEY] = str(basket.pk)
    return basket


def add_to_basket(request, product, quantity):
    """Adds to the browser's basket, or to a new one."""
    basket = current_basket(request) or start_basket(request)
    try:
        basket.add(product, quantity)
    except BasketPaid:
        # Just now, in another tab.
        start_basket(request).add(product, quantity)
    # It is kept from now on, not from when it was started.
    request.session.modified = True
