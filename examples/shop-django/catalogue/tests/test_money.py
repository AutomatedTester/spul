from django.test import SimpleTestCase

from catalogue.templatetags.money import pounds


class PoundsTests(SimpleTestCase):
    def test_reads_as_pounds_and_pence(self):
        self.assertEqual(pounds(123450), "£1,234.50")
        self.assertEqual(pounds(5), "£0.05")
        self.assertEqual(pounds(0), "£0.00")
