from django.test import TestCase

from catalogue.models import Product


class CatalogueTests(TestCase):
    def test_lists_every_product_with_its_price(self):
        response = self.client.get("/")
        for product in Product.objects.all():
            self.assertContains(response, f'<a href="/products/{product.slug}">{product.name}</a>', html=True)
        self.assertContains(response, "£39.95")

    def test_a_search_keeps_its_words(self):
        response = self.client.get("/", {"q": "campfire MUG"})
        self.assertContains(response, 'value="campfire MUG"')
        self.assertContains(response, "Enamel mug")
        self.assertNotContains(response, "Hand grinder")

    def test_a_search_that_finds_nothing_says_so(self):
        response = self.client.get("/", {"q": "<teapot>"})
        self.assertContains(response, "No products match “&lt;teapot&gt;”.")

    def test_a_search_for_what_no_text_holds_is_no_error(self):
        self.assertEqual(self.client.get("/", {"q": "mug\0"}).status_code, 200)

    def test_a_new_product_has_a_picture_too(self):
        Product.objects.create(sku="NEW", slug="new", name="New", price=1)
        self.assertContains(self.client.get("/products/new"), "<svg")


class ProductTests(TestCase):
    url = "/products/enamel-mug"

    def test_shows_the_product(self):
        response = self.client.get(self.url)
        self.assertContains(response, "<h1>Enamel mug</h1>", html=True)
        self.assertContains(response, "Holds 350 ml, survives a campfire, and chips with character.")
        self.assertContains(response, "£12.00")

    def test_adding_it_says_so_once_and_counts_it(self):
        response = self.client.post(self.url, {"quantity": "2"}, follow=True)
        self.assertRedirects(response, self.url)
        self.assertContains(response, "<p>Added 2 × Enamel mug to your basket.</p>", count=1, html=True)
        self.assertEqual(response.context["basket_count"], 2)
        self.assertNotContains(self.client.get(self.url), "Added")

    def test_a_quantity_that_is_not_one_is_refused_and_kept(self):
        for quantity in ("", "0", "100", "two", "1.5"):
            with self.subTest(quantity=quantity):
                response = self.client.post(self.url, {"quantity": quantity})
                self.assertContains(response, "Enter a quantity from 1 to 99.", count=1)
                self.assertContains(response, 'aria-invalid="true"')
                if quantity:
                    self.assertContains(response, f'value="{quantity}"')

    def test_a_basket_holds_ninety_nine_of_it(self):
        self.client.post(self.url, {"quantity": "60"})
        response = self.client.post(self.url, {"quantity": "60"})
        self.assertContains(response, "A basket holds 99 of each product, and that would be more.")
        self.assertEqual(response.context["basket_count"], 60)


class ErrorPageTests(TestCase):
    def test_an_address_with_nothing_there(self):
        for url in ("/no-such-page", "/products/teapot", "/orders/1001"):
            with self.subTest(url=url):
                response = self.client.get(url)
                self.assertContains(response, "<h1>Page not found</h1>", status_code=404, html=True)
                self.assertContains(response, "Go to the catalogue", status_code=404)

    def test_a_page_that_cannot_be_read_can_be_tried_again(self):
        self.client.raise_request_exception = False
        with self.settings(ROOT_URLCONF="catalogue.tests.broken_urls"), self.assertLogs("django.request"):
            read = self.client.get("/")
            sent = self.client.post("/")
        for response in (read, sent):
            self.assertContains(response, "Something went wrong. Try again in a moment.", status_code=500)
            self.assertContains(response, 'aria-label="Shop"', status_code=500)
        self.assertContains(read, "Try again</button>", status_code=500)
        self.assertNotContains(sent, "Try again</button>", status_code=500)
