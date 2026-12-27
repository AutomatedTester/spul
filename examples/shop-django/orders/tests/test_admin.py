from django.contrib.auth.models import User
from django.test import TestCase
from django.urls import reverse
from django_tasks_db.models import DBTaskResult

from orders.tasks import send_receipt

from .helpers import basket_of, buy


class OrderAdminTests(TestCase):
    def setUp(self):
        self.client.force_login(User.objects.create_superuser("staff"))
        self.sent, self.unsent = buy(basket_of(MUG=1)), buy(basket_of(BEANS=1))
        send_receipt.call(self.sent.number)
        DBTaskResult.objects.all().delete()

    def test_an_order_is_not_deleted(self):
        response = self.client.get(reverse("admin:orders_order_delete", args=[self.sent.number]))
        self.assertEqual(response.status_code, 403)

    def test_a_receipt_that_never_went_can_be_sent_again(self):
        response = self.client.post(
            reverse("admin:orders_order_changelist"),
            {"action": "send_receipts", "_selected_action": [self.sent.number, self.unsent.number]},
            follow=True,
        )
        self.assertContains(response, "Receipts on their way: 1.")
        self.assertEqual(DBTaskResult.objects.get().args_kwargs["args"], [self.unsent.number])
