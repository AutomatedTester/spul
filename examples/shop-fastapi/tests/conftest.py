from collections.abc import Iterator
from pathlib import Path

import psycopg
import pytest
from alembic import command
from alembic.config import Config
from fastapi.testclient import TestClient
from psycopg import sql
from psycopg.conninfo import make_conninfo
from sqlmodel import Session, text

from app.config import settings

HERE = Path(__file__).parent

# Before the shop is imported: the tests have a database beside its own, pages
# that need no React build, and send no email.
OWN = settings.database
settings.database_url = OWN.set(database=f"{OWN.database}_test").render_as_string(hide_password=False)
settings.web_dir = HERE / "pages"
settings.resend_api_key = None

from app.db import engine, get_session  # noqa: E402
from app.main import app  # noqa: E402

HOME = {"name": "Sam Taylor", "address": "12 Candlemaker Row", "town": "Edinburgh", "postcode": "EH1 2QE"}


@pytest.fixture(scope="session", autouse=True)
def database() -> Iterator[None]:
    """A new one, as the migrations make it."""
    server = make_conninfo(settings.conninfo, dbname="postgres")
    name = sql.Identifier(settings.database.database or "")
    with psycopg.connect(server, autocommit=True) as connection:
        connection.execute(sql.SQL("DROP DATABASE IF EXISTS {} WITH (FORCE)").format(name))
        connection.execute(sql.SQL("CREATE DATABASE {}").format(name))
        command.upgrade(Config(toml_file=HERE.parent / "pyproject.toml"), "heads")
        yield
        engine.dispose()
        connection.execute(sql.SQL("DROP DATABASE {} WITH (FORCE)").format(name))


@pytest.fixture
def session() -> Iterator[Session]:
    """What a test does is undone after it, commits and all."""
    with engine.connect() as connection:
        transaction = connection.begin()
        with Session(connection, join_transaction_mode="create_savepoint") as session:
            yield session
        transaction.rollback()


@pytest.fixture
def client(session: Session) -> Iterator[TestClient]:
    app.dependency_overrides[get_session] = lambda: session
    yield TestClient(app)
    app.dependency_overrides.clear()


@pytest.fixture
def committed() -> Iterator[TestClient]:
    """For what takes more than one connection: a client whose changes last,
    until the test is over."""
    yield TestClient(app)
    with Session(engine) as session:
        session.exec(text('TRUNCATE cart, "order", procrastinate_jobs CASCADE'))  # type: ignore[call-overload]
        session.commit()


@pytest.fixture
def cards(database: None) -> dict[str, int]:
    return {card["last4"]: card["id"] for card in TestClient(app).get("/api/cards").json()["cards"]}


def cart_of(client: TestClient, **quantities: int) -> str:
    """The address of a new cart with these in it."""
    cart = f"/api/carts/{client.post('/api/carts').json()['cart']['id']}"
    for sku, quantity in quantities.items():
        response = client.post(f"{cart}/items", json={"sku": sku.replace("_", "-"), "quantity": quantity})
        assert response.status_code == 200, response.text
    return cart
