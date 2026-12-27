import pytest
from fastapi.testclient import TestClient


def test_every_product_is_listed_in_order(client: TestClient) -> None:
    response = client.get("/api/products")
    products = response.json()["products"]
    assert [product["sku"] for product in products] == ["BEANS-250", "MUG", "FILTERS-100", "GRINDER"]
    assert products[1] == {
        "sku": "MUG",
        "slug": "enamel-mug",
        "name": "Enamel mug",
        "description": "Holds 350 ml, survives a campfire, and chips with character.",
        "unit_cents": 1200,
    }


@pytest.mark.parametrize(
    ("words", "found"),
    [
        ("mug", ["enamel-mug"]),
        ("campfire MUG", ["enamel-mug"]),
        ("  steel  ", ["hand-grinder"]),
        ("mug steel", []),
        ("teapot", []),
        ("%", []),
        ("mug\0", ["enamel-mug"]),
    ],
)
def test_a_search_finds_each_word_in_the_name_or_the_description(
    client: TestClient, words: str, found: list[str]
) -> None:
    products = client.get("/api/products", params={"q": words}).json()["products"]
    assert [product["slug"] for product in products] == found


def test_a_product_has_an_address(client: TestClient) -> None:
    assert client.get("/api/products/hand-grinder").json()["product"]["name"] == "Hand grinder"
    response = client.get("/api/products/teapot")
    assert response.status_code == 404
    assert response.json() == {"error": "unknown_product", "slug": "teapot"}
