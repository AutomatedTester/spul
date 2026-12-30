import pytest
import responses
from sqlalchemy.pool import StaticPool

from returns_api import create_app
from returns_api.extensions import db


@pytest.fixture
def app():
    app = create_app(
        {
            "TESTING": True,
            "SQLALCHEMY_DATABASE_URI": "sqlite://",
            "SQLALCHEMY_ENGINE_OPTIONS": {"poolclass": StaticPool},
            "CARRIER_URL": "https://carrier.test",
            "CARRIER_KEY": "a-secret",
        }
    )
    with app.app_context():
        db.create_all()
    return app


@pytest.fixture
def client(app):
    return app.test_client()


@pytest.fixture
def carrier():
    with responses.RequestsMock(assert_all_requests_are_fired=False) as mock:
        yield mock
