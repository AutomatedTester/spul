from datetime import UTC, datetime
from unittest import mock

from django.test import TestCase

from customers.models import Card


class CardTests(TestCase):
    def setUp(self):
        self.card = Card.objects.get(last4="0005")

    def at(self, *when):
        return mock.patch("django.utils.timezone.now", return_value=datetime(*when, tzinfo=UTC))

    def test_works_until_the_end_of_its_month(self):
        with self.at(2025, 11, 30, 23, 59):
            self.assertFalse(self.card.expired)
            self.assertEqual(self.card.label, "Visa ending 0005, expires 11/2025")

    def test_has_expired_from_the_next(self):
        with self.at(2025, 12, 1):
            self.assertTrue(self.card.expired)
            self.assertEqual(self.card.label, "Visa ending 0005, expired 11/2025")
