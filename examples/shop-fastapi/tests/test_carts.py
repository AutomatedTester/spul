from typing import Any

import pytest
from fastapi.testclient import TestClient

from tests.conftest import cart_of

JSON = {"Content-Type": "application/json"}


def quantities(client: TestClient, cart: str) -> list[tuple[str, int]]:
    lines = client.get(cart).json()["cart"]["quote"]["lines"]
    return [(line["sku"], line["quantity"]) for line in lines]


def test_a_new_cart_is_empty(client: TestClient) -> None:
    response = client.post("/api/carts")
    assert response.status_code == 201
    cart = response.json()["cart"]
    assert cart == {
        "id": cart["id"],
        "code": None,
        "code_refused": None,
        "quote": {
            "lines": [],
            "subtotal_cents": 0,
            "discount": None,
            "tax_cents": 0,
            "total_cents": 0,
            "currency": "GBP",
        },
    }


def test_a_cart_is_priced(client: TestClient) -> None:
    quote = client.get(cart_of(client, MUG=2, BEANS_250=1)).json()["cart"]["quote"]
    assert quote["lines"] == [
        {"sku": "MUG", "name": "Enamel mug", "quantity": 2, "unit_cents": 1200, "line_cents": 2400},
        {"sku": "BEANS-250", "name": "House blend beans, 250 g", "quantity": 1, "unit_cents": 850, "line_cents": 850},
    ]
    assert (quote["subtotal_cents"], quote["tax_cents"], quote["total_cents"]) == (3250, 650, 3900)


def test_adding_what_is_there_adds_to_its_line(client: TestClient) -> None:
    cart = cart_of(client, MUG=1, BEANS_250=1)
    client.post(f"{cart}/items", json={"sku": "MUG", "quantity": 2})
    assert quantities(client, cart) == [("MUG", 3), ("BEANS-250", 1)]


def test_a_line_holds_ninety_nine(client: TestClient) -> None:
    cart = cart_of(client, MUG=98)
    response = client.post(f"{cart}/items", json={"sku": "MUG", "quantity": 2})
    assert (response.status_code, response.json()) == (422, {"error": "bad_quantity"})
    assert quantities(client, cart) == [("MUG", 98)]


def test_a_quantity_is_set_and_none_removes_the_line(client: TestClient) -> None:
    cart = cart_of(client, MUG=1, BEANS_250=1)
    client.put(f"{cart}/items/MUG", json={"quantity": 5})
    assert quantities(client, cart) == [("MUG", 5), ("BEANS-250", 1)]
    response = client.put(f"{cart}/items/MUG", json={"quantity": 0})
    assert response.json()["cart"]["quote"]["total_cents"] == 1020
    assert quantities(client, cart) == [("BEANS-250", 1)]
    client.put(f"{cart}/items/MUG", json={"quantity": 1})
    assert quantities(client, cart) == [("BEANS-250", 1), ("MUG", 1)]


@pytest.mark.parametrize("quantity", [0, 100, -1, "1", 1.5, None, True])
def test_a_quantity_that_is_not_one_is_refused(client: TestClient, quantity: Any) -> None:
    response = client.post(f"{cart_of(client)}/items", json={"sku": "MUG", "quantity": quantity})
    assert (response.status_code, response.json()) == (422, {"error": "bad_quantity"})


def test_there_is_no_such_product_or_cart(client: TestClient) -> None:
    cart = cart_of(client)
    response = client.post(f"{cart}/items", json={"sku": "TEAPOT", "quantity": 1})
    assert (response.status_code, response.json()) == (422, {"error": "unknown_sku", "sku": "TEAPOT"})
    response = client.post(f"{cart}/items", content=r'{"sku": "\ud800", "quantity": 1}', headers=JSON)
    assert (response.status_code, response.json()) == (422, {"error": "unknown_sku"})
    for unknown in ("0", "999999", "99999999999999999999", "mug"):
        response = client.get(f"/api/carts/{unknown}")
        assert (response.status_code, response.json()) == (404, {"error": "unknown_cart"})


def test_a_code_is_applied_until_it_is_removed(client: TestClient) -> None:
    cart = cart_of(client, MUG=2, BEANS_250=1)
    applied = client.put(f"{cart}/code", json={"code": " welcome10 "}).json()["cart"]
    assert applied["code"] == "WELCOME10"
    assert applied["quote"]["discount"] == {"code": "WELCOME10", "percent": 10, "cents": 325}
    assert (applied["quote"]["tax_cents"], applied["quote"]["total_cents"]) == (585, 3510)
    removed = client.delete(f"{cart}/code").json()["cart"]
    assert (removed["code"], removed["quote"]["total_cents"]) == (None, 3900)


@pytest.mark.parametrize(
    ("code", "refusal"),
    [
        ("nope", {"error": "unknown_code", "code": "NOPE"}),
        ("bulk", {"error": "code_needs_more", "code": "BULK", "min_subtotal_cents": 5000}),
        ("  ", {"error": "bad_code"}),
        (None, {"error": "bad_code"}),
    ],
)
def test_a_code_that_gives_nothing_is_refused(client: TestClient, code: Any, refusal: dict[str, Any]) -> None:
    cart = cart_of(client, MUG=1)
    client.put(f"{cart}/code", json={"code": "WELCOME10"})
    response = client.put(f"{cart}/code", json={"code": code})
    assert (response.status_code, response.json()) == (422, refusal)
    assert client.get(cart).json()["cart"]["code"] == "WELCOME10"


def test_a_code_gives_what_the_subtotal_has_earned(client: TestClient) -> None:
    cart = cart_of(client, MUG=5)
    assert client.put(f"{cart}/code", json={"code": "BULK"}).json()["cart"]["quote"]["discount"]["percent"] == 5
    more = client.put(f"{cart}/items/MUG", json={"quantity": 9}).json()["cart"]
    assert more["quote"]["discount"]["percent"] == 10
    fewer = client.put(f"{cart}/items/MUG", json={"quantity": 1}).json()["cart"]
    assert (fewer["code"], fewer["quote"]["discount"]) == ("BULK", None)
    assert fewer["code_refused"] == {"error": "code_needs_more", "code": "BULK", "min_subtotal_cents": 5000}
