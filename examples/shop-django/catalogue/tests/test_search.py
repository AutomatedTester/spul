from django.test import TestCase

from catalogue.models import Product


class SearchTests(TestCase):
    def found(self, words):
        return [product.slug for product in Product.objects.search(words)]

    def test_each_word_is_somewhere_in_the_name_or_the_description(self):
        self.assertEqual(self.found("campfire MUG"), ["enamel-mug"])
        self.assertEqual(self.found("batteries"), ["hand-grinder"])
        self.assertEqual(self.found("campfire grinder"), [])

    def test_no_words_find_everything(self):
        self.assertEqual(len(self.found("  ")), 4)

    def test_signs_that_mean_something_to_the_database_are_only_signs(self):
        self.assertEqual(self.found("%"), [])
        self.assertEqual(self.found("_"), [])
