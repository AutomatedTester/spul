import json

import pytest

from returns_api.extensions import db

LABELS = "https://carrier.test/v1/labels"
ASKED = {
    "order": 1001,
    "email": "sam@example.com",
    "reason": "damaged",
    "items": [{"sku": "TEE", "quantity": 1}, {"sku": "MUG", "quantity": 2}],
}


def test_a_return_comes_with_its_label(client, carrier):
    carrier.post(LABELS, status=201, json={"label_url": "https://labels.example/1.pdf"})
    answer = client.post("/returns", json=ASKED)
    assert answer.status_code == 201
    assert answer.headers["location"] == "/returns/1"
    assert answer.json["status"] == "awaiting_parcel"
    assert answer.json["label_url"] == "https://labels.example/1.pdf"
    assert [item["sku"] for item in client.get("/returns/1").json["items"]] == ["MUG", "TEE"]

    [call] = carrier.calls
    assert call.request.headers["authorization"] == "Bearer a-secret"
    assert call.request.headers["idempotency-key"] == "return-1"
    assert json.loads(call.request.body) == {"reference": "return-1", "email": "sam@example.com", "pieces": 3}


@pytest.mark.parametrize(
    "answer",
    [
        {"status": 422},
        {"body": "<p>Busy</p>"},
        {"json": {}},
        {"body": "null"},
        {"json": ["https://labels.example/1.pdf"]},
        {"json": {"label_url": None}},
        {"json": {"label_url": ""}},
    ],
)
def test_a_return_stands_without_its_label(client, carrier, answer):
    refusal = carrier.post(LABELS, **answer)
    assert client.post("/returns", json=ASKED).json["status"] == "label_pending"
    assert client.post("/returns/1/label").status_code == 502
    assert client.post("/returns/1/received").status_code == 409

    carrier.remove(refusal)
    carrier.post(LABELS, json={"label_url": "https://labels.example/1.pdf"})
    assert client.post("/returns/1/label").json["status"] == "awaiting_parcel"


def test_a_label_that_comes_late_leaves_a_received_parcel_received(client, carrier):
    carrier.post(LABELS, status=422)
    client.post("/returns", json=ASKED)
    carrier.reset()

    def slowly(_request):
        # While the carrier is at it, another request gets the label, and the parcel arrives.
        carrier.reset()
        carrier.post(LABELS, json={"label_url": "https://labels.example/1.pdf"})
        client.post("/returns/1/label")
        client.post("/returns/1/received")
        return 200, {}, json.dumps({"label_url": "https://labels.example/late.pdf"})

    carrier.add_callback("POST", LABELS, slowly)
    late = client.post("/returns/1/label").json
    assert late["status"] == "received"
    assert late["label_url"] == "https://labels.example/1.pdf"


def test_an_order_has_one_return_under_way(client, carrier):
    carrier.post(LABELS, json={"label_url": "https://labels.example/1.pdf"})
    client.post("/returns", json=ASKED)
    assert client.post("/returns", json=ASKED).status_code == 409
    assert client.post("/returns/1/received").json["status"] == "received"
    assert client.post("/returns/1/received").status_code == 409
    assert client.post("/returns", json=ASKED).status_code == 201


def test_each_field_that_is_wrong_is_named(client):
    item = {"sku": "MUG", "quantity": 1}
    wrong = {"order": 0, "email": "sam", "reason": "bored", "items": [item, item], "gift": True}
    answer = client.post("/returns", json=wrong)
    assert answer.status_code == 400
    assert set(answer.json["fields"]) == {"order", "email", "reason", "items", "gift"}


@pytest.mark.parametrize("item", [{"sku": "MUG\0", "quantity": 1}, {"sku": "\ud800", "quantity": 1}, {"sku": "MUG", "quantity": 0}, {"quantity": 1}, "MUG"])
def test_an_item_that_is_wrong_is_named(client, item):
    answer = client.post("/returns", json={**ASKED, "items": [item]})
    assert answer.status_code == 400
    assert list(answer.json["fields"]) == ["items"]


def test_what_is_not_there_is_a_404_and_what_is_no_json_a_400(client):
    assert client.get("/returns/9").status_code == 404
    assert client.get("/refunds").json["error"] == "Not Found"
    assert client.post("/returns", data="{", content_type="application/json").status_code == 400


def test_a_body_that_is_too_large_is_refused(client):
    assert client.post("/returns", json={**ASKED, "email": "s" * 150_000}).status_code == 413


def test_a_method_that_is_not_allowed_is_answered_with_those_that_are(client):
    answer = client.delete("/returns")
    assert answer.status_code == 405
    assert answer.json["error"] == "Method Not Allowed"
    assert "POST" in answer.headers["allow"]


def test_a_query_that_fails_is_logged_without_the_customers_data(app, client, caplog):
    app.config["PROPAGATE_EXCEPTIONS"] = False
    with app.app_context():
        db.drop_all()
    assert client.post("/returns", json=ASKED).status_code == 500
    assert "INSERT INTO returns" in caplog.text
    assert "sam@example.com" not in caplog.text
