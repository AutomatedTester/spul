"""The shop's worker: ``celery worker``, which says when it is ready."""

import os
import sys

from celery.signals import worker_ready
from shop import app


@worker_ready.connect
def ready(**_):
    # Not sys.stdout, which Celery sends to its log.
    print("listening 0", file=sys.__stdout__, flush=True)


options = os.environ.get("WORKER_OPTIONS", "--concurrency=1").split()
app.worker_main(["worker", "--queues=mail,celery", "--loglevel=WARNING", *options])
