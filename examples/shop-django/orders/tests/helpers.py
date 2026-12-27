from basket.models import Basket
from catalogue.models import Product
from customers.models import Card, Customer
from orders.checkout import place_order

HOME = {
    "name": "Sam Taylor",
    "address": "12 Candlemaker Row",
    "town": "Edinburgh",
    "postcode": "EH1 2QE",
}


def stock():
    """What a sale needs, for a TransactionTestCase: one of those empties the
    database after itself, with what the migrations put there."""
    for sku, name, price in [("MUG", "Enamel mug", 1200), ("BEANS-250", "House blend beans, 250 g", 850)]:
        Product.objects.get_or_create(sku=sku, defaults={"slug": sku.lower(), "name": name, "price": price})
    sam, _ = Customer.objects.get_or_create(email="sam@example.com", defaults={"name": "Sam Taylor"})
    expiry = {"expires_month": 12, "expires_year": 2030}
    Card.objects.get_or_create(last4="4242", defaults={"customer": sam, "brand": "Visa", **expiry})


def basket_of(**quantities):
    basket = Basket.objects.create()
    for sku, quantity in quantities.items():
        basket.add(Product.objects.get(sku__startswith=sku), quantity)
    return basket


def buy(basket, last4="4242", total=None):
    if total is None:
        total = basket.quote().total
    return place_order(basket, Customer.objects.get(), Card.objects.get(last4=last4), HOME, total)
