from datetime import timedelta
from unittest import mock

from anymail.exceptions import AnymailAPIError
from django.core import mail
from django.core.management import call_command
from django.test import TestCase, TransactionTestCase
from django.utils import timezone
from django_tasks_db.models import DBTaskResult

from orders.tasks import MOST_TRIES, send_receipt

from .helpers import basket_of, buy, stock


def down():
    """The mail provider does not answer."""
    return mock.patch("orders.tasks.send_mail", side_effect=AnymailAPIError("503"))


class ReceiptTests(TestCase):
    def setUp(self):
        self.order = buy(basket_of(MUG=2, BEANS=1))

    def test_a_receipt_says_what_was_bought(self):
        send_receipt.call(self.order.number)
        self.order.refresh_from_db()
        self.assertIsNotNone(self.order.receipt_sent_at)
        [message] = mail.outbox
        self.assertEqual(message.to, ["sam@example.com"])
        self.assertEqual(message.subject, f"Your receipt for order {self.order.number}")
        [(html, _)] = message.alternatives
        for body in (message.body, html):
            self.assertIn("2 × Enamel mug", body)
            self.assertIn("£39.00", body)
            self.assertIn("12 Candlemaker Row", body)

    def test_a_receipt_goes_once(self):
        send_receipt.call(self.order.number)
        send_receipt.call(self.order.number)
        self.assertEqual(len(mail.outbox), 1)

    def test_it_is_tried_again_ten_minutes_after_the_provider_fails(self):
        DBTaskResult.objects.all().delete()
        now = timezone.now()
        with (
            down(),
            mock.patch("django.utils.timezone.now", return_value=now),
            self.assertLogs("orders.tasks"),
        ):
            send_receipt.call(self.order.number)
        self.order.refresh_from_db()
        self.assertIsNone(self.order.receipt_sent_at)
        again = DBTaskResult.objects.get()
        self.assertEqual(again.run_after, now + timedelta(minutes=10))
        self.assertEqual(again.args_kwargs, {"args": [self.order.number], "kwargs": {"tried": 1}})
        send_receipt.call(self.order.number, tried=1)
        self.assertEqual(len(mail.outbox), 1)

    def test_it_gives_up_in_the_end(self):
        with down(), self.assertRaises(AnymailAPIError):
            send_receipt.call(self.order.number, tried=MOST_TRIES - 1)


class WorkerTests(TransactionTestCase):
    def test_the_worker_sends_the_receipt_of_an_order_that_was_placed(self):
        stock()
        order = buy(basket_of(MUG=1))
        call_command("db_worker", batch=True, startup_delay=False, verbosity=0)
        order.refresh_from_db()
        self.assertIsNotNone(order.receipt_sent_at)
        self.assertEqual(len(mail.outbox), 1)
