"""The sample's app with the paths that the conformance suite asks every
service for (probe/conformance/fixtures/README.md), in a blueprint as the
app's own routes are. It is served as in production, by waitress."""

import contextlib
import http.client
import os
import random
import socket
import ssl
import sys
import threading
import time
from pathlib import Path
from urllib.parse import urlsplit

import requests
import waitress
from flask import Blueprint, request
from sqlalchemy import text

sys.path.insert(0, str(Path(__file__).parents[1]))

from returns_api import create_app  # noqa: E402
from returns_api.config import DEFAULTS, database_uri  # noqa: E402
from returns_api.extensions import db  # noqa: E402

try:
    from spul_probe import declare, job
except ImportError:
    declare = job = None

bp = Blueprint("conformance", __name__)
declared = {}
PLAIN = {"content-type": "text/plain"}


@bp.get("/hello")
def hello():
    return "hello", PLAIN


@bp.get("/pid")
def pid():
    return str(os.getpid()), PLAIN


@bp.get("/status")
def status():
    return "status", request.args.get("code", type=int), PLAIN


@bp.get("/later")
def later():
    ms = request.args.get("ms", type=int)
    time.sleep(ms / 1000)
    return f"later {ms}", PLAIN


@bp.get("/now")
def now():
    return {"now": time.time() * 1000, "monotonic": time.monotonic() * 1000}


@bp.get("/random")
def rand():
    return {"random": random.random()}


@bp.route("/call", methods=["GET", "POST"])
def call():
    # The URL can come in the body, so the call starts after the body is read.
    target = request.get_data(as_text=True) if request.method == "POST" else request.args["url"]
    if "via" not in request.args:
        return requests.get(target, timeout=30).content, PLAIN
    url = urlsplit(target)
    if url.scheme == "https":
        ca = os.environ["OTHER_CA"] if request.args["via"] == "own" else None
        context = ssl.create_default_context(cafile=ca)
        connection = http.client.HTTPSConnection(url.hostname, url.port, context=context)
    else:
        connection = http.client.HTTPConnection(url.hostname, url.port)
    with contextlib.closing(connection):
        connection.request("GET", url.path or "/")
        return connection.getresponse().read(), PLAIN


@bp.get("/connect")
def connect():
    try:
        socket.create_connection((request.args["host"], request.args.get("port", type=int))).close()
    except OSError as error:
        return str(error), 502, PLAIN
    return "connected", PLAIN


@bp.get("/declare")
def declare_work():
    declared[request.args["id"]] = declare(request.args["id"]) if declare else lambda: None
    return "declared", PLAIN


@bp.get("/end")
def end_work():
    declared.pop(request.args["id"], lambda: None)()
    return "ended", PLAIN


@bp.get("/job")
def queue_job():
    queued = job("jobs", "send-receipt", request.args["id"]) if job else None
    fail = "fail" in request.args
    cancel = "cancel" in request.args

    def run():
        if queued and cancel:
            return queued.cancelled()
        with contextlib.suppress(RuntimeError), queued.run() if queued else contextlib.nullcontext():
            if fail:
                raise RuntimeError("boom")

    if queued:
        queued.queued()
    threading.Timer(request.args.get("ms", 0, type=int) / 1000, run).start()
    return "queued", 202, PLAIN


@bp.get("/query")
def query():
    selected = db.session.execute(
        text(
            """SELECT id, name
                 FROM items
                WHERE id > :id"""
        ),
        {"id": 1},
    ).all()
    updated = db.session.execute(
        text(
            """UPDATE items
                  SET name = name
                WHERE id <= :id"""
        ),
        {"id": 2},
    )
    db.session.commit()
    return {"selected": len(selected), "updated": updated.rowcount}


@bp.get("/sleep")
def sleep():
    db.session.execute(text("SELECT pg_sleep(:s)"), {"s": request.args.get("s", type=float)})
    return "slept", PLAIN


if __name__ == "__main__":
    # Most checks give it no database, and ask nothing of one.
    url = os.environ.get("DATABASE_URL")
    app = create_app({**DEFAULTS, "SQLALCHEMY_DATABASE_URI": database_uri(url) if url else "sqlite://"})
    app.register_blueprint(bp)
    if url:
        # As Spul does when it asks whether the app is ready: SQLAlchemy looks
        # the database over on its first connection.
        app.test_client().get("/healthz")
    server = waitress.create_server(app, host="127.0.0.1", port=int(os.environ.get("PORT", "0")), threads=8)
    print(f"listening {server.effective_port}", flush=True)
    server.run()
