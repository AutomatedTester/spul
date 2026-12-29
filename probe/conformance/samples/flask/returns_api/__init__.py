"""A shop's returns API: customers send orders back, and a carrier books a
label for each parcel."""

from collections.abc import Mapping
from typing import Any

from flask import Flask

from . import errors, health, returns
from .carrier import Carrier
from .config import from_environment
from .extensions import db, migrate


def create_app(config: Mapping[str, Any] | None = None) -> Flask:
    app = Flask(__name__)
    app.config["MAX_CONTENT_LENGTH"] = 100 * 1024
    app.config.from_mapping(from_environment() if config is None else config)

    db.init_app(app)
    migrate.init_app(app, db)
    app.extensions["carrier"] = Carrier(app.config["CARRIER_URL"], app.config["CARRIER_KEY"])

    errors.init_app(app)
    app.register_blueprint(health.bp)
    app.register_blueprint(returns.bp)
    return app
