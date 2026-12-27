from concurrent.futures import ThreadPoolExecutor
from datetime import UTC, datetime
from typing import Any

import pytest
from fastapi.testclient import TestClient
from sqlmodel import Session, select, text

from app import models
from app.models import Order, Product
from tests.conftest import HOME, cart_of


def pay(client: TestClient, cart: str, card: int, **changes: Any) -> Any:
    return client.post(f"{cart}/checkout", json={"card": card, "delivery": HOME | changes})


def test_paying_places_an_order(client: TestClient, session: Session, cards: dict[str, int]) -> None:
    cart = cart_of(client, MUG=2, BEANS_250=1)
    client.put(f"{cart}/code", json={"code": "WELCOME10"})
    response = pay(client, cart, cards["4242"], name=" Sam Taylor ", postcode="eh12qe")
    assert response.status_code == 201
    order = response.json()["order"]
    assert order["number"] >= 1001
    assert (order["subtotal_cents"], order["tax_cents"], order["total_cents"]) == (3250, 585, 3510)
    assert order["discount"] == {"code": "WELCOME10", "percent": 10, "cents": 325}
    assert order["card"] == {"brand": "Visa", "last4": "4242"}
    assert order["delivery"] == HOME
    assert order["email"] == {"to": "sam@example.com", "status": "queued"}

    # It stays as it was when a price changes.
    session.exec(select(Product).where(Product.sku == "MUG")).one().unit_cents = 1
    session.commit()
    assert client.get(f"/api/orders/{order['number']}").json()["order"] == order


def test_its_receipt_is_queued_with_the_order(client: TestClient, session: Session, cards: dict[str, int]) -> None:
    order = pay(client, cart_of(client, MUG=1), cards["4242"]).json()["order"]
    queued = session.exec(text("SELECT task_name, args FROM procrastinate_jobs")).all()  # type: ignore[call-overload]
    assert [tuple(job) for job in queued] == [("app.jobs.send_receipt", {"number": order["number"]})]


def test_a_cart_that_is_paid_for_stays_as_it_is(client: TestClient, cards: dict[str, int]) -> None:
    cart = cart_of(client, MUG=1)
    number = pay(client, cart, cards["4242"]).json()["order"]["number"]
    closed = (409, {"error": "cart_closed", "order": number})
    for response in (
        pay(client, cart, cards["4242"]),
        client.post(f"{cart}/items", json={"sku": "MUG", "quantity": 1}),
        client.put(f"{cart}/items/MUG", json={"quantity": 0}),
        client.put(f"{cart}/code", json={"code": "WELCOME10"}),
        client.delete(f"{cart}/code"),
    ):
        assert (response.status_code, response.json()) == closed


def test_an_expired_card_pays_for_nothing(client: TestClient, cards: dict[str, int]) -> None:
    response = pay(client, cart_of(client, MUG=1), cards["0005"])
    card = {"brand": "Visa", "last4": "0005", "expiry": "11/2025"}
    assert (response.status_code, response.json()) == (402, {"error": "card_expired", "card": card})
    assert client.get("/api/orders").json() == {"orders": []}


def test_a_card_works_until_the_end_of_its_month(client: TestClient, monkeypatch: pytest.MonkeyPatch) -> None:
    for today, expired in (
        (datetime(2025, 11, 30, 23, 59, tzinfo=UTC), False),
        (datetime(2025, 12, 1, tzinfo=UTC), True),
    ):
        monkeypatch.setattr(models, "now", lambda today=today: today)
        assert client.get("/api/cards").json()["cards"][2]["expired"] is expired


def test_a_cart_with_nothing_in_it_is_no_order(client: TestClient, cards: dict[str, int]) -> None:
    response = pay(client, cart_of(client), cards["4242"])
    assert (response.status_code, response.json()) == (409, {"error": "cart_empty"})


def test_only_a_saved_card_pays(client: TestClient, cards: dict[str, int]) -> None:
    for card in (999, str(cards["4242"]), True, None):
        response = client.post(f"{cart_of(client, MUG=1)}/checkout", json={"card": card, "delivery": HOME})
        assert (response.status_code, response.json()) == (422, {"error": "unknown_card"})


@pytest.mark.parametrize(
    ("delivery", "fields"),
    [
        (HOME | {"postcode": "EH1"}, ["postcode"]),
        (HOME | {"name": " ", "town": "a\0"}, ["name", "town"]),
        ({}, ["name", "address", "town", "postcode"]),
        (None, ["name", "address", "town", "postcode"]),
    ],
)
def test_a_delivery_names_the_fields_that_are_wrong(
    client: TestClient, cards: dict[str, int], delivery: Any, fields: list[str]
) -> None:
    cart = cart_of(client, MUG=1)
    response = client.post(f"{cart}/checkout", json={"card": cards["4242"], "delivery": delivery})
    assert (response.status_code, response.json()) == (422, {"error": "bad_delivery", "fields": fields})


def test_an_address_may_be_long(client: TestClient, cards: dict[str, int]) -> None:
    order = pay(client, cart_of(client, MUG=1), cards["4242"], address="Flat 1, " * 100).json()["order"]
    assert len(order["delivery"]["address"]) == 799


def test_times_are_in_utc(client: TestClient, session: Session, cards: dict[str, int]) -> None:
    session.exec(text("SET LOCAL timezone = 'Asia/Tokyo'"))  # type: ignore[call-overload]
    order = pay(client, cart_of(client, MUG=1), cards["4242"]).json()["order"]
    assert order["placed_at"].endswith("Z")
    assert client.get("/api/orders").json()["orders"][0]["placed_at"] == order["placed_at"]


def test_orders_are_listed_newest_first(client: TestClient, cards: dict[str, int]) -> None:
    numbers = [pay(client, cart_of(client, MUG=1), cards["4242"]).json()["order"]["number"] for _ in range(2)]
    orders = client.get("/api/orders").json()["orders"]
    assert [order["number"] for order in orders] == numbers[::-1]
    assert orders[0].keys() == {"number", "placed_at", "total_cents"}


def test_someone_else_s_order_is_not_there(client: TestClient, session: Session, cards: dict[str, int]) -> None:
    number = pay(client, cart_of(client, MUG=1), cards["4242"]).json()["order"]["number"]
    ada = models.Customer(name="Ada", email="ada@example.com")
    session.add(ada)
    session.get_one(Order, number).customer = ada
    session.commit()
    for unknown in (number, "mug", 0):
        response = client.get(f"/api/orders/{unknown}")
        assert (response.status_code, response.json()) == (404, {"error": "unknown_order"})


def test_two_payments_at_the_same_time_place_one_order(committed: TestClient, cards: dict[str, int]) -> None:
    cart = cart_of(committed, MUG=1)
    with ThreadPoolExecutor(4) as pool:
        responses = list(pool.map(lambda _: pay(committed, cart, cards["4242"]), range(4)))
    assert sorted(response.status_code for response in responses) == [201, 409, 409, 409]
    [order] = committed.get("/api/orders").json()["orders"]
    assert {r.json()["order"] for r in responses if r.status_code == 409} == {order["number"]}
