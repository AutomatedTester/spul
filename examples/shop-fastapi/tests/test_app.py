from concurrent.futures import ThreadPoolExecutor

import pytest
from fastapi.testclient import TestClient
from psycopg.conninfo import conninfo_to_dict

from app.config import Settings
from app.db import get_session
from app.main import app


def test_every_address_that_is_not_the_api_is_the_pages(client: TestClient) -> None:
    for address in ("/", "/products/enamel-mug", "/orders/1001", "/no/such/page"):
        response = client.get(address, headers={"Accept": "text/html"})
        assert response.status_code == 200
        assert "The pages" in response.text


def test_their_files_are_served_and_a_missing_one_is_not_a_page(client: TestClient) -> None:
    assert "javascript" in client.get("/assets/app.js").headers["Content-Type"]
    assert client.get("/assets/old.js").status_code == 404


def test_a_browser_asks_for_a_page_again_and_keeps_the_files_it_names(client: TestClient) -> None:
    assert client.get("/basket", headers={"Accept": "text/html"}).headers["Cache-Control"] == "no-cache"
    assert "immutable" in client.get("/assets/app.js").headers["Cache-Control"]
    assert "Cache-Control" not in client.get("/assets/old.js").headers


def test_the_api_answers_in_json_when_there_is_nothing(client: TestClient) -> None:
    for response in (client.get("/api/teapots"), client.post("/api/teapots"), client.get("/api")):
        assert (response.status_code, response.json()) == (404, {"error": "not_found"})


def test_a_body_that_is_not_json_is_refused(client: TestClient) -> None:
    response = client.post("/api/carts/1/items", content="{", headers={"Content-Type": "application/json"})
    assert (response.status_code, response.json()) == (400, {"error": "bad_json"})


def test_it_is_healthy(client: TestClient) -> None:
    assert client.get("/healthz").json() == {"ok": True}


def test_an_error_is_json_too(monkeypatch: pytest.MonkeyPatch) -> None:
    def broken() -> None:
        raise RuntimeError

    monkeypatch.setitem(app.dependency_overrides, get_session, broken)
    response = TestClient(app, raise_server_exceptions=False).get("/api/products")
    assert (response.status_code, response.json()) == (500, {"error": "internal"})


def test_many_requests_at_once_take_turns(committed: TestClient) -> None:
    """More than there are threads, which are more than there are connections."""
    with committed, ThreadPoolExecutor(120) as pool:
        carts = [f"/api/carts/{committed.post('/api/carts').json()['cart']['id']}" for _ in range(2)]
        addresses = ["/api/cards", *carts] * 40
        responses = list(pool.map(committed.get, addresses, timeout=20))
    assert {response.status_code for response in responses} == {200}


@pytest.mark.parametrize(
    ("url", "conninfo"),
    [
        (
            "postgres://sam:s%20%40%2B%3F@db:5433/shop",
            {"user": "sam", "password": "s @+?", "host": "db", "port": "5433"},
        ),
        ("postgresql:///shop?options=-c%20search_path%3Dpublic", {"options": "-c search_path=public"}),
    ],
)
def test_the_worker_connects_as_the_shop_does(url: str, conninfo: dict[str, str]) -> None:
    assert conninfo_to_dict(Settings(database_url=url).conninfo) == {"dbname": "shop", **conninfo}
