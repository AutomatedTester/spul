from django.utils.functional import SimpleLazyObject

from .models import Customer


class CustomerMiddleware:
    """Has ``request.customer``. The shop has one, who is always signed in."""

    def __init__(self, get_response):
        self.get_response = get_response

    def __call__(self, request):
        request.customer = SimpleLazyObject(lambda: Customer.objects.earliest("pk"))
        return self.get_response(request)
