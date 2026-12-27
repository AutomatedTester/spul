import asyncio
import json
from datetime import UTC, datetime, timedelta
from typing import Any

import httpx
import pytest
from fastapi.testclient import TestClient
from pydantic import SecretStr
from sqlmodel import Session, text

from app import mail
from app.config import settings
from app.db import engine
from app.jobs import jobs, retry_stalled_jobs, send_receipt
from tests.conftest import HOME, cart_of


class Resend:
    """The mail provider, as far as the shop uses it."""

    def __init__(self) -> None:
        self.status = 200
        self.requests: list[httpx.Request] = []

    def post(self, url: str, **options: Any) -> httpx.Response:
        def answer(request: httpx.Request) -> httpx.Response:
            self.requests.append(request)
            return httpx.Response(self.status, json={"id": "1"})

        with httpx.Client(transport=httpx.MockTransport(answer)) as client:
            return client.post(url, **options)


@pytest.fixture
def resend(monkeypatch: pytest.MonkeyPatch) -> Resend:
    provider = Resend()
    monkeypatch.setattr(settings, "resend_api_key", SecretStr("re_secret"))
    monkeypatch.setattr(mail.httpx, "post", provider.post)
    return provider


def work() -> None:
    """Runs a worker until nothing is due."""

    async def worker() -> None:
        async with jobs.open_async():
            await jobs.run_worker_async(wait=False, install_signal_handlers=False, listen_notify=False)

    # The loop that psycopg needs on Windows, as `procrastinate worker` runs it.
    asyncio.run(worker(), loop_factory=asyncio.SelectorEventLoop)


@pytest.fixture
def number(committed: TestClient, cards: dict[str, int]) -> int:
    """An order's, that has just been placed."""
    cart = cart_of(committed, MUG=2, BEANS_250=1)
    committed.put(f"{cart}/code", json={"code": "WELCOME10"})
    order = committed.post(f"{cart}/checkout", json={"card": cards["4242"], "delivery": HOME}).json()["order"]
    return int(order["number"])


def sql(statement: str) -> None:
    with Session(engine) as session:
        session.exec(text(statement))  # type: ignore[call-overload]
        session.commit()


def status(client: TestClient, number: int) -> str:
    return str(client.get(f"/api/orders/{number}").json()["order"]["email"]["status"])


def test_a_worker_sends_the_receipt(committed: TestClient, resend: Resend, number: int) -> None:
    assert status(committed, number) == "queued"
    work()
    assert status(committed, number) == "sent"
    [request] = resend.requests
    assert request.url == "https://api.resend.com/emails"
    assert request.headers["Authorization"] == "Bearer re_secret"
    assert request.headers["Idempotency-Key"] == f"receipt-{number}"
    email = json.loads(request.content)
    assert (email["to"], email["subject"]) == (["sam@example.com"], f"Your receipt for order {number}")
    for line in ("2 × Enamel mug: £24.00", "Discount WELCOME10 (10%): −£3.25", "Total: £35.10", "12 Candlemaker Row"):
        assert line in email["text"]


def test_a_receipt_goes_once(resend: Resend, number: int) -> None:
    send_receipt(number)
    send_receipt(number)
    assert len(resend.requests) == 1


def test_it_is_tried_again_ten_minutes_after_the_provider_fails(
    committed: TestClient, resend: Resend, number: int
) -> None:
    resend.status = 503
    before = datetime.now(UTC)
    work()
    assert len(resend.requests) == 1
    assert status(committed, number) == "failed"
    with Session(engine) as session:
        [again] = session.exec(  # type: ignore[call-overload]
            text("SELECT scheduled_at FROM procrastinate_jobs WHERE status = 'todo' AND args ? 'number'")
        ).scalars()
        assert timedelta(minutes=10) <= again - before < timedelta(minutes=11)
    sql("UPDATE procrastinate_jobs SET scheduled_at = now()")
    resend.status = 200
    work()
    assert status(committed, number) == "sent"


def test_it_gives_up_after_five_times(committed: TestClient, resend: Resend, number: int) -> None:
    resend.status = 503
    for _ in range(7):
        sql("UPDATE procrastinate_jobs SET scheduled_at = now() WHERE status = 'todo'")
        work()
    assert len(resend.requests) == 5
    assert status(committed, number) == "failed"


def test_a_job_whose_worker_was_killed_is_run_again(committed: TestClient, resend: Resend, number: int) -> None:
    sql(
        """
        WITH killed AS (
            INSERT INTO procrastinate_workers (last_heartbeat) VALUES (now() - interval '1 hour') RETURNING id
        )
        UPDATE procrastinate_jobs SET status = 'doing', worker_id = killed.id FROM killed
        """
    )

    async def retry() -> None:
        async with jobs.open_async():
            await retry_stalled_jobs.configure().defer_async(timestamp=0)

    asyncio.run(retry(), loop_factory=asyncio.SelectorEventLoop)
    work()
    assert status(committed, number) == "sent"
