"""What the probe takes for ``celery beat``, which is work while it starts."""

import os
import sys

import pytest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src"))

from spul_probe import _celery_beat  # noqa: E402


@pytest.mark.parametrize(
    "command",
    [
        "/venv/bin/celery -A shop beat",
        "/venv/bin/celery beat -A shop",
        "-m celery --app=shop -q beat -l INFO",
        "-u -X dev -m celery --workdir /srv/shop -A shop beat",
    ],
)
def test_celery_beat_is_known_by_its_command(command):
    assert _celery_beat._is_beat(command.split())


@pytest.mark.parametrize(
    "command",
    [
        "",
        "-m celery",
        "-m celery -A",
        "/venv/bin/celery -A shop worker -Q beat",
        "/venv/bin/celery -A beat worker",
        "/venv/bin/celery -A shop worker --beat",
        "-m celery --workdir /srv/beat -A shop worker -n beat",
        "/venv/bin/watchmedo auto-restart -- celery -A shop beat",
        "-m pytest tests/celery tests/beat",
        "-c pass celery beat",
    ],
)
def test_nothing_else_is_taken_for_it(command):
    assert not _celery_beat._is_beat(command.split())
