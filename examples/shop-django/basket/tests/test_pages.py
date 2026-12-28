from unittest import mock

from django.test import TestCase

from basket.models import Basket
from orders.tests.helpers import buy

HTMX = {"HX-Request": "true"}


class BasketPageTests(TestCase):
    def add(self, slug, quantity=1):
        self.client.post(f"/products/{slug}", {"quantity": quantity})

    def change(self, response, line, change, **headers):
        """Presses a button of the nth line of a page."""
        pk = response.context["lines"][line].pk
        return self.client.post(f"/basket/lines/{pk}", {"change": change}, follow=True, headers=headers)

    def assertTotals(self, response, **amounts):
        for name, amount in amounts.items():
            row = f'<th scope="row">{name.capitalize() if name != "vat" else "VAT"}</th><td>{amount}</td>'
            self.assertContains(response, row, html=True)

    def test_an_empty_one_says_so(self):
        response = self.client.get("/basket")
        self.assertContains(response, "Your basket is empty.")
        self.assertNotContains(response, "Order summary")

    def test_shows_each_line_and_the_total(self):
        self.add("enamel-mug", 2)
        self.add("house-blend-beans")
        response = self.client.get("/basket")
        self.assertContains(response, "<p>2 × £12.00</p>", html=True)
        self.assertContains(response, '<p class="price">£24.00</p>', html=True)
        self.assertTotals(response, subtotal="£32.50", vat="£6.50", total="£39.00")

    def test_each_button_changes_its_line(self):
        self.add("enamel-mug", 2)
        self.add("house-blend-beans")
        response = self.change(self.client.get("/basket"), 1, "more")
        self.assertRedirects(response, "/basket")
        self.assertTotals(response, total="£49.20")
        response = self.change(response, 0, "fewer")
        self.assertTotals(response, total="£34.80")
        response = self.change(response, 1, "remove")
        self.assertTotals(response, total="£14.40")
        response = self.change(response, 0, "fewer")
        self.assertContains(response, "Your basket is empty.")

    def test_with_htmx_only_the_contents_and_the_count_are_sent(self):
        self.add("enamel-mug")
        response = self.change(self.client.get("/basket"), 0, "more", **HTMX)
        self.assertEqual(response.redirect_chain, [])
        self.assertNotContains(response, "<html")
        self.assertContains(response, 'id="basket"')
        self.assertContains(
            response, '<span id="basket-count" class="count" aria-hidden="true" hx-swap-oob="true">2</span>', html=True
        )

    def test_offers_no_more_than_ninety_nine(self):
        self.add("enamel-mug", 99)
        response = self.client.get("/basket")
        self.assertContains(response, 'aria-label="One more" disabled')
        response = self.change(response, 0, "more")
        self.assertContains(response, "99 × £12.00")

    def test_a_line_of_another_browser_cannot_be_changed(self):
        self.add("enamel-mug", 2)
        mine = self.client.get("/basket")
        other = self.client_class()
        other.post("/products/enamel-mug", {"quantity": "1"})
        other.post(f"/basket/lines/{mine.context['lines'][0].pk}", {"change": "remove"})
        self.assertContains(self.client.get("/basket"), "2 × £12.00")

    def test_is_kept_when_the_browser_is_closed(self):
        self.add("enamel-mug")
        self.assertGreater(self.client.cookies["sessionid"]["max-age"], 60 * 60 * 24 * 30)

    def test_is_kept_from_when_something_was_last_added(self):
        self.add("enamel-mug")
        response = self.client.post("/products/enamel-mug", {"quantity": "1"})
        self.assertIn("sessionid", response.cookies)

    def test_the_browser_keeps_no_copy_of_a_page_to_go_back_to(self):
        for page in ("/", "/products/enamel-mug", "/basket"):
            self.assertIn("no-store", self.client.get(page)["Cache-Control"])
        self.assertNotIn("Cache-Control", self.client.post("/products/enamel-mug", {"quantity": ""}))

    def test_what_is_added_as_the_basket_is_paid_for_goes_into_the_next(self):
        self.add("enamel-mug")
        paid = Basket.objects.get()
        buy(paid)
        # As the request that adds saw it, just before.
        with mock.patch("basket.session.current_basket", return_value=paid):
            self.add("hand-grinder")
        [line] = self.client.get("/basket").context["lines"]
        self.assertEqual(str(line), "1 × Hand grinder")

    def test_a_change_to_a_basket_as_it_is_paid_for_changes_nothing(self):
        self.add("enamel-mug", 2)
        paid = Basket.objects.get()
        [line] = paid.lines()
        buy(paid)
        with mock.patch("basket.views.current_basket", return_value=paid):
            for change in ("more", "fewer", "remove"):
                self.client.post(f"/basket/lines/{line.pk}", {"change": change})
            self.client.post("/basket/code/remove")
        self.assertEqual(paid.count(), 2)


class DiscountCodeTests(TestCase):
    def setUp(self):
        self.client.post("/products/enamel-mug", {"quantity": "2"})

    def apply(self, code):
        return self.client.post("/basket", {"code": code}, follow=True)

    def test_a_code_is_applied_until_it_is_removed(self):
        response = self.apply(" welcome10 ")
        self.assertContains(response, "<p>WELCOME10 applied.</p>", html=True)
        self.assertContains(response, "<th scope='row'>Discount WELCOME10 (10%)</th><td>−£2.40</td>", html=True)
        self.assertNotContains(response, "Discount code")
        response = self.client.post("/basket/code/remove", follow=True)
        self.assertContains(response, "Discount code")
        self.assertNotContains(response, "WELCOME10")

    def test_one_that_does_not_apply_says_why_and_is_kept(self):
        for code, why in {
            "NOPE": "NOPE is not a discount code.",
            "BULK": "BULK needs a subtotal of £50.00 or more.",
            "": "Enter a discount code.",
        }.items():
            with self.subTest(code=code):
                response = self.apply(code)
                self.assertContains(response, why, count=1)
                if code:
                    self.assertContains(response, f'value="{code}"')

    def test_one_that_no_longer_applies_says_why(self):
        self.client.post("/products/hand-grinder", {"quantity": "1"})
        response = self.apply("BULK")
        self.assertContains(response, "BULK applied.")
        grinder = response.context["lines"][1].pk
        response = self.client.post(f"/basket/lines/{grinder}", {"change": "remove"}, follow=True)
        self.assertContains(response, "BULK needs a subtotal of £50.00 or more.")
        self.assertNotContains(response, "−£")
        self.assertContains(response, "Remove BULK")
