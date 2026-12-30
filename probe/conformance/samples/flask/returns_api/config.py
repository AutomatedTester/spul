import os
from typing import Any

DEFAULTS = {"CARRIER_URL": "https://api.parcels.example", "CARRIER_KEY": "test-key"}


def from_environment() -> dict[str, Any]:
    if not os.environ.get("DATABASE_URL"):
        raise RuntimeError("DATABASE_URL is not set")
    config: dict[str, Any] = {name: os.environ.get(name, default) for name, default in DEFAULTS.items()}
    config["SQLALCHEMY_DATABASE_URI"] = database_uri(os.environ["DATABASE_URL"])
    config["SQLALCHEMY_ENGINE_OPTIONS"] = {"pool_pre_ping": True}
    return config


def database_uri(url: str) -> str:
    """The URL with the driver SQLAlchemy is to use, psycopg 3."""
    scheme, rest = url.split("://", 1)
    return f"postgresql+psycopg://{rest}" if scheme in ("postgres", "postgresql") else url
