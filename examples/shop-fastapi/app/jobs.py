"""What is done after a request is answered. Jobs are rows in the shop's
database, which `procrastinate worker` runs."""

from procrastinate import App, JobContext, PsycopgConnector, RetryStrategy
from sqlmodel import Session

from app import mail
from app.config import settings
from app.db import engine
from app.models import Order, Receipt

jobs = App(connector=PsycopgConnector(conninfo=settings.conninfo))


def pounds(cents: int) -> str:
    return f"£{cents // 100:,}.{cents % 100:02}"


def receipt(order: Order) -> str:
    lines = [f"{item.quantity} × {item.name}: {pounds(item.quantity * item.unit_cents)}" for item in order.items]
    if order.discount_code:
        lines.append(f"Discount {order.discount_code} ({order.discount_percent}%): −{pounds(order.discount_cents)}")
    lines.append(f"VAT: {pounds(order.tax_cents)}")
    lines.append(f"Total: {pounds(order.total_cents)}, paid with {order.card_brand} ending {order.card_last4}")
    address = [order.name, order.address, order.town, order.postcode]
    return "\n".join(["Thank you for your order.", "", *lines, "", "It goes to:", *address, ""])


# Five times in all.
@jobs.task(retry=RetryStrategy(max_attempts=4, wait=600))
def send_receipt(number: int) -> None:
    """Emails an order's receipt. When the mail provider fails, it is tried
    again ten minutes later."""
    with Session(engine) as session:
        order = session.get_one(Order, number)
        if order.receipt == Receipt.SENT:
            return
        try:
            mail.send(
                to=order.customer.email,
                subject=f"Your receipt for order {number}",
                text=receipt(order),
                once=f"receipt-{number}",
            )
        except Exception:
            order.receipt = Receipt.FAILED
            session.commit()
            raise
        order.receipt = Receipt.SENT
        session.commit()


@jobs.periodic(cron="*/10 * * * *")
@jobs.task(queueing_lock="retry_stalled_jobs", pass_context=True)
async def retry_stalled_jobs(context: JobContext, timestamp: int) -> None:
    """Runs the jobs again that a worker had when it was killed."""
    for job in await jobs.job_manager.get_stalled_jobs():
        await jobs.job_manager.retry_job(job)
