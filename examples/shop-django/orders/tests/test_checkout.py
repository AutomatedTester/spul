from concurrent.futures import ThreadPoolExecutor
from importlib import import_module
from unittest import mock

from django.apps import apps
from django.core.management import call_command
from django.db import connection
from django.test import TestCase, TransactionTestCase
from django_tasks_db.models import DBTaskResult

from basket.models import BasketPaid
from catalogue.models import Product
from customers.models import Card
from orders.checkout import CardExpired, NothingToBuy, TotalChanged
from orders.models import Order

from .helpers import basket_of, buy, stock


class PlaceOrderTests(TestCase):
    def test_an_order_keeps_what_was_bought_as_it_was(self):
        basket = basket_of(MUG=2, BEANS=1)
        basket.use_code("welcome10")
        order = buy(basket)
        Product.objects.update(price=1, name="Changed")
        order.refresh_from_db()
        self.assertEqual([str(item) for item in order.items.all()], ["2 × Enamel mug", "1 × House blend beans, 250 g"])
        self.assertEqual((order.subtotal, order.discount, order.vat, order.total), (3250, 325, 585, 3510))
        self.assertEqual((order.discount_code, order.discount_percent), ("WELCOME10", 10))
        self.assertEqual(order.paid_with, "Visa ending 4242")

    def test_paying_twice_for_a_basket_places_one_order(self):
        basket = basket_of(MUG=1)
        self.assertEqual(buy(basket), buy(basket))
        self.assertEqual(Order.objects.count(), 1)
        self.assertEqual(DBTaskResult.objects.count(), 1)

    def test_an_expired_card_pays_for_nothing(self):
        with self.assertRaises(CardExpired):
            buy(basket_of(MUG=1), last4="0005")
        self.assertEqual(Order.objects.count(), 0)

    def test_an_empty_basket_is_no_order(self):
        with self.assertRaises(NothingToBuy):
            buy(basket_of())

    def test_nothing_is_charged_but_what_the_customer_saw(self):
        basket = basket_of(MUG=1)
        seen = basket.quote().total
        basket.add(Product.objects.get(sku="MUG"), 98)
        with self.assertRaises(TotalChanged):
            buy(basket, total=seen)
        self.assertEqual(Order.objects.count(), 0)

    def test_a_basket_that_is_paid_for_does_not_change(self):
        basket = basket_of(MUG=1)
        mug = Product.objects.get(sku="MUG")
        buy(basket)
        for change in (lambda: basket.add(mug), lambda: basket.remove(mug), lambda: basket.use_code("BULK")):
            with self.assertRaises(BasketPaid):
                change()
        self.assertEqual(basket.count(), 1)


class PayingAtOnceTests(TransactionTestCase):
    def setUp(self):
        stock()

    def test_two_payments_at_the_same_time_place_one_order(self):
        basket = basket_of(MUG=1)

        def pay(_):
            try:
                return buy(basket).number
            finally:
                connection.close()

        with ThreadPoolExecutor(4) as pool:
            numbers = set(pool.map(pay, range(4)))
        self.assertEqual(len(numbers), 1)
        self.assertEqual(Order.objects.count(), 1)

    def test_an_order_totals_what_it_lists_when_a_price_changes_meanwhile(self):
        basket = basket_of(MUG=1)
        expired = Card.expired.fget

        def expired_after_a_change(card):
            """Paying looks at the card once it has read the basket."""
            Product.objects.update(price=1)
            return expired(card)

        with mock.patch.object(Card, "expired", property(expired_after_a_change)):
            order = buy(basket)
        self.assertEqual(order.subtotal, sum(item.total for item in order.items.all()))


class NumberTests(TestCase):
    def test_orders_are_numbered_from_1001(self):
        with connection.cursor() as cursor:
            # No test puts the sequence back, so this reads how it is set up.
            cursor.execute("SELECT start_value FROM pg_sequences WHERE sequencename = 'orders_order_number_seq'")
            self.assertEqual(cursor.fetchone(), (1001,))


class MigrationTests(TransactionTestCase):
    """Going back a migration and forward again keeps what the shop has."""

    def setUp(self):
        stock()

    def test_what_the_migrations_add_is_added_once(self):
        for name in (
            "catalogue.migrations.0002_products",
            "basket.migrations.0002_discounts",
            "customers.migrations.0002_sam",
        ):
            [operation] = import_module(name).Migration.operations
            operation.code(apps, None)
            operation.code(apps, None)
        self.assertEqual(Product.objects.filter(sku="MUG").count(), 1)

    def test_orders_are_numbered_on_from_the_last(self):
        first = buy(basket_of(MUG=1))
        call_command("migrate", "orders", "0001", verbosity=0)
        call_command("migrate", "orders", verbosity=0)
        self.assertGreater(buy(basket_of(MUG=1)).number, first.number)
