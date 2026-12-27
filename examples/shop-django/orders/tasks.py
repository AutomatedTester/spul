import logging
from datetime import timedelta

from django.core.mail import send_mail
from django.tasks import task
from django.template.loader import render_to_string
from django.utils import timezone

from .models import Order

logger = logging.getLogger(__name__)

RETRY_AFTER = timedelta(minutes=10)
MOST_TRIES = 6


@task
def send_receipt(number, tried=0):
    """Emails an order's receipt, and tries again later when that fails."""
    order = Order.objects.select_related("customer").get(pk=number)
    if order.receipt_sent_at:
        return
    context = {"order": order, "items": order.items.all()}
    try:
        send_mail(
            subject=f"Your receipt for order {order.number}",
            message=render_to_string("orders/email/receipt.txt", context),
            html_message=render_to_string("orders/email/receipt.html", context),
            from_email=None,
            recipient_list=[order.customer.email],
        )
    except Exception:
        tried += 1
        if tried == MOST_TRIES:
            raise
        logger.warning("The receipt for order %s was not sent", number, exc_info=True)
        send_receipt.using(run_after=timezone.now() + RETRY_AFTER).enqueue(number, tried=tried)
        return
    order.receipt_sent_at = timezone.now()
    order.save(update_fields=["receipt_sent_at"])
