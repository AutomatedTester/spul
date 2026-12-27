from django.utils.functional import SimpleLazyObject

from .session import current_basket


def basket(request):
    """How many things the header says are in the basket."""

    def count():
        basket = current_basket(request)
        return basket.count() if basket else 0

    return {"basket_count": SimpleLazyObject(count)}
