import pytest

from pricing.app import make_app
from pricing.quote import Product, Tier


class FakeStore:
    """The store's interface, over fixed data instead of Postgres."""

    def __init__(self):
        self.tier_lookups = []

    async def ready(self):
        return True

    async def products(self):
        return [
            Product("BEANS-250", "House blend beans, 250 g", 850, "house-blend-beans", "Chocolate and hazelnut."),
            Product("MUG", "Enamel mug", 1200, "enamel-mug", "Holds 350 ml, survives a campfire."),
        ]

    async def tiers(self, code):
        self.tier_lookups.append(code)
        return [Tier(0, 10)] if code == "WELCOME10" else []


@pytest.fixture
def store():
    return FakeStore()


@pytest.fixture
async def client(aiohttp_client, store):
    return await aiohttp_client(make_app(store))


async def test_healthz_answers_once_the_store_is_ready(client):
    r = await client.get("/healthz")
    assert r.status == 200
    assert await r.json() == {"ok": True}


async def test_products_lists_the_catalogue_in_order(client):
    r = await client.get("/products")
    assert r.status == 200
    assert await r.json() == {
        "products": [
            {
                "sku": "BEANS-250",
                "name": "House blend beans, 250 g",
                "unit_cents": 850,
                "slug": "house-blend-beans",
                "description": "Chocolate and hazelnut.",
            },
            {
                "sku": "MUG",
                "name": "Enamel mug",
                "unit_cents": 1200,
                "slug": "enamel-mug",
                "description": "Holds 350 ml, survives a campfire.",
            },
        ]
    }


@pytest.mark.parametrize(
    ("q", "found"),
    [
        ("mug", ["MUG"]),
        ("campfire MUG", ["MUG"]),  # one word from the description, one from the name
        ("hazel", ["BEANS-250"]),  # part of a word
        ("mug beans", []),  # every word has to be there
        ("350", ["MUG"]),
        ("%", []),  # a character, not a wildcard
        ("  ", ["BEANS-250", "MUG"]),
    ],
)
async def test_a_search_finds_products_with_every_word(client, q, found):
    r = await client.get("/products", params={"q": q})
    assert r.status == 200
    assert [p["sku"] for p in (await r.json())["products"]] == found


async def test_a_product_is_found_by_its_slug(client):
    r = await client.get("/products/enamel-mug")
    assert r.status == 200
    assert (await r.json())["product"] == {
        "sku": "MUG",
        "name": "Enamel mug",
        "unit_cents": 1200,
        "slug": "enamel-mug",
        "description": "Holds 350 ml, survives a campfire.",
    }


async def test_an_unknown_slug_is_404(client):
    r = await client.get("/products/teapot")
    assert r.status == 404
    assert await r.json() == {"error": "unknown_product", "slug": "teapot"}


async def test_quote_prices_the_lines_with_the_code(client, store):
    r = await client.post("/quote", json={"lines": [{"sku": "MUG", "quantity": 2}], "code": "WELCOME10"})
    assert r.status == 200
    body = await r.json()
    assert body["subtotal_cents"] == 2400
    assert body["discount"] == {"code": "WELCOME10", "percent": 10, "cents": 240}
    assert body["total_cents"] == 2592
    assert store.tier_lookups == ["WELCOME10"]


async def test_quote_without_a_code_looks_up_no_tiers(client, store):
    r = await client.post("/quote", json={"lines": [{"sku": "MUG", "quantity": 1}]})
    assert r.status == 200
    assert store.tier_lookups == []


async def test_a_refused_quote_is_422_with_the_reason(client):
    r = await client.post("/quote", json={"lines": [{"sku": "MUG", "quantity": 1}], "code": "NOPE"})
    assert r.status == 422
    assert await r.json() == {"error": "unknown_code", "code": "NOPE"}


@pytest.mark.parametrize("body", [b"lines", b"\xff"])
async def test_a_body_that_is_not_json_is_400(client, body):
    r = await client.post("/quote", data=body, headers={"content-type": "application/json"})
    assert r.status == 400
    assert await r.json() == {"error": "bad_json"}


async def test_lines_must_be_a_list(client):
    r = await client.post("/quote", json={"lines": "MUG"})
    assert r.status == 422
    assert (await r.json())["error"] == "bad_lines"
