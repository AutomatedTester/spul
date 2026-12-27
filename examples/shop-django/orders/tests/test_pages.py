from datetime import UTC, datetime

from django.test import TestCase

from customers.models import Card, Customer
from orders.models import Order

from .helpers import HOME


class CheckoutPageTests(TestCase):
    def setUp(self):
        self.client.post("/products/house-blend-beans", {"quantity": "1"})
        self.cards = {card.last4: card.pk for card in Card.objects.all()}

    def pay(self, card="4242", **changes):
        """Presses Pay on the page the basket has now, or on one of an earlier ``total``."""
        page = self.client.get("/checkout", follow=True).context
        form = {**HOME, "card": self.cards.get(card, ""), "total": page["quote"].total if "quote" in page else ""}
        return self.client.post("/checkout", form | changes, follow=True)

    def test_offers_the_saved_cards_and_the_total(self):
        response = self.client.get("/checkout")
        self.assertContains(response, "Visa ending 4242, expires 12/2030")
        self.assertContains(response, "Mastercard ending 4444, expires 08/2028")
        self.assertContains(response, "Visa ending 0005, expired 11/2025")
        self.assertContains(response, "Pay £10.20")
        self.assertContains(response, '<label for="id_name">Full name</label>', html=True)
        self.assertNotContains(response, 'role="alert" class="notice bad"><p>')

    def test_names_everything_that_is_missing_once(self):
        response = self.client.post("/checkout", {})
        for sentence in (
            "Enter your full name.",
            "Enter your address.",
            "Enter your town or city.",
            "Enter your postcode.",
            "Choose a card.",
        ):
            self.assertContains(response, sentence, count=1)
        self.assertContains(response, 'aria-describedby="id_name_error"')
        self.assertContains(response, 'id="id_name_error"', count=1)

    def test_a_refused_form_keeps_what_was_typed(self):
        response = self.pay(postcode="EH1")
        self.assertContains(response, "Enter a full UK postcode, such as EH1 1YZ.", count=1)
        self.assertContains(response, 'value="Sam Taylor"')
        self.assertContains(response, 'value="EH1"')
        self.assertContains(response, "checked", count=1)
        self.assertEqual(Order.objects.count(), 0)

    def test_an_expired_card_is_declined(self):
        response = self.pay(card="0005")
        self.assertContains(
            response, "<p>Your Visa ending 0005 expired in 11/2025. Choose another card.</p>", html=True
        )
        self.assertContains(response, 'value="12 Candlemaker Row"')
        self.assertEqual(Order.objects.count(), 0)

    def test_someone_else_s_card_cannot_be_used(self):
        ada = Customer.objects.create(name="Ada", email="ada@example.com")
        card = Card.objects.create(customer=ada, brand="Visa", last4="1111", expires_month=1, expires_year=2099)
        self.assertContains(self.pay(card=card.pk), "Choose a card.")

    def test_paying_shows_the_order_and_ends_the_basket(self):
        response = self.pay(postcode="eh12qe")
        order = Order.objects.get()
        self.assertRedirects(response, f"/orders/{order.number}")
        self.assertContains(response, f"<h1>Order {order.number}</h1>", html=True)
        self.assertContains(response, "Thank you. Your order is confirmed.", count=1)
        self.assertContains(response, "Paid £10.20 with Visa ending 4242.")
        self.assertContains(response, "EH1 2QE")
        self.assertNotContains(self.client.get(order.get_absolute_url()), "Thank you.")
        self.assertContains(self.client.get("/basket"), "Your basket is empty.")
        self.client.post("/products/enamel-mug", {"quantity": "1"})
        self.assertNotContains(self.client.get("/basket"), "House blend beans")

    def test_a_second_press_of_pay_shows_the_same_order(self):
        first = self.pay()
        self.assertRedirects(self.pay(), first.redirect_chain[0][0])
        self.assertRedirects(self.pay(name=""), first.redirect_chain[0][0])
        self.assertEqual(Order.objects.count(), 1)

    def test_a_total_the_page_did_not_show_is_not_charged(self):
        self.client.post("/products/enamel-mug", {"quantity": "1"})
        response = self.pay(total=1020)
        self.assertContains(
            response, "<p>Your basket has changed. Check it, and pay the new total.</p>", count=1, html=True
        )
        self.assertContains(response, "Pay £24.60")
        self.assertContains(response, '<input type="hidden" name="total" value="2460">', html=True)
        self.assertEqual(Order.objects.count(), 0)

    def test_there_is_no_checkout_without_a_basket(self):
        self.pay()
        self.assertRedirects(self.client.get("/checkout"), "/basket")


class OrdersPageTests(TestCase):
    def buy_a_mug(self):
        self.client.post("/products/enamel-mug", {"quantity": "1"})
        card = Card.objects.get(last4="4242")
        self.client.post("/checkout", {**HOME, "card": card.pk, "total": 1440})
        return Order.objects.first()

    def test_says_when_there_are_none(self):
        self.assertContains(self.client.get("/orders"), "You have not ordered anything yet.")

    def test_lists_the_newest_first(self):
        for _ in range(2):
            self.buy_a_mug()
        Order.objects.update(placed_at=datetime(2026, 1, 1, 23, 59, tzinfo=UTC))
        response = self.client.get("/orders")
        newest, oldest = response.context["orders"]
        self.assertEqual(newest.number, oldest.number + 1)
        self.assertContains(response, "1 January 2026", count=2)
        self.assertContains(response, "£14.40", count=2)

    def test_an_order_says_where_its_receipt_is(self):
        order = self.buy_a_mug()
        url = order.get_absolute_url()
        self.assertContains(self.client.get(url), "A receipt is on its way to sam@example.com.")
        order.receipt_sent_at = order.placed_at
        order.save()
        self.assertContains(self.client.get(url), "A receipt was sent to sam@example.com.")

    def test_someone_else_s_order_is_not_there(self):
        order = self.buy_a_mug()
        order.customer = Customer.objects.create(name="Ada", email="ada@example.com")
        order.save()
        self.assertEqual(self.client.get(order.get_absolute_url()).status_code, 404)
