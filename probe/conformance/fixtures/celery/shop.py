"""The shop's Celery app and its tasks, as its web server and its worker both
know them."""

import os
import signal
import subprocess
import sys
import time

from celery import Celery
from celery.schedules import crontab
from celery.signals import beat_init

app = Celery("shop", broker=os.environ["REDIS_URL"], backend=os.environ["REDIS_URL"])
app.conf.task_routes = {"mail.*": {"queue": "mail"}}
app.conf.broker_connection_retry_on_startup = True
app.conf.timezone = "Europe/Amsterdam"
app.conf.beat_schedule = {
    "report": {"task": "orders.pick", "schedule": crontab(hour=4, minute=0), "args": ("report",)},
    "stock": {"task": "orders.pack", "schedule": 15 * 60, "args": (["stock"],)},
}


@beat_init.connect
def ready(**_):
    # Not sys.stdout, which Celery sends to its log.
    print("listening 0", file=sys.__stdout__, flush=True)


class Down(Exception):
    pass


@app.task(name="mail.receipt", bind=True, max_retries=1)
def receipt(self, email):
    if email.startswith("bounces"):
        raise ValueError("the mailbox does not exist")
    if email.startswith("full"):
        raise self.retry(exc=Down("the mailbox is full"), countdown=600)
    return {"sent": email, "at": time.time(), "headers": sorted(k for k in vars(self.request) if k.startswith("spul"))}


@app.task(name="mail.flaky", autoretry_for=(Down,), retry_backoff=60, retry_jitter=False, max_retries=2)
def flaky():
    raise Down("no answer")


@app.task(name="orders.pick")
def pick(part):
    return part


@app.task(name="orders.pack")
def pack(parts):
    return parts


@app.task(name="orders.handed", bind=True)
def handed(self):
    raise self.replace(pick.s("another"))


@app.task(name="orders.film")
def film(seconds):
    """Another program makes it, in real time."""
    subprocess.run([sys.executable, "-SE", "-c", "import time; time.sleep(%s)" % seconds], check=True)


@app.task(name="orders.crash", acks_late=True, reject_on_worker_lost=True)
def crash(times):
    """Takes its process with it, as the system does with one that needs too much memory."""
    if app.backend.client.incr("crashes") <= times:
        os.kill(os.getpid(), signal.SIGKILL)


@app.task(name="orders.nested")
def nested():
    receipt.delay("ada@example.com")
