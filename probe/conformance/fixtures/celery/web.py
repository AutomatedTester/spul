"""The shop's web server: it takes orders, and leaves the rest to Celery."""

import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from celery import chain, chord, group
from shop import app, film, flaky, handed, nested, pack, pick, receipt


def ids(result):
    return {"job": result.id}


ROUTES = {
    "/orders": lambda b: ids(receipt.delay(b["email"])),
    "/reminders": lambda b: ids(receipt.apply_async((b["email"],), countdown=b["hours"] * 3600)),
    "/orders/until": lambda b: ids(receipt.apply_async((b["email"],), countdown=b["hours"] * 3600, expires=60)),
    "/revoke": lambda b: app.control.revoke(b["job"], terminate=b.get("terminate", False)),
    "/flaky": lambda b: ids(flaky.delay()),
    "/packages": lambda b: ids(chord(group(pick.s(part) for part in b["parts"]), pack.s()).delay()),
    "/chain": lambda b: ids(chain(pick.s("one"), pick.si("two")).delay()),
    "/handed": lambda b: ids(handed.delay()),
    "/nested": lambda b: ids(nested.delay()),
    "/films": lambda b: ids(film.apply_async((b["seconds"],), **b.get("options", {}))),
    "/unknown": lambda b: ids(app.send_task("orders.nobody")),
    "/result": lambda b: app.AsyncResult(b["job"]).get(timeout=5, propagate=False),
    "/now": lambda b: ids(receipt.apply(("ada@example.com",))),
}


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("content-length") or 0)) or "{}")
        try:
            status, answer = 200, ROUTES[self.path](body)
        except Exception as e:  # noqa: BLE001
            status, answer = 500, {"error": repr(e)}
        data = json.dumps(answer, default=str).encode()
        self.send_response(status)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


server = ThreadingHTTPServer(("127.0.0.1", int(os.environ["PORT"])), Handler)
print("listening %d" % server.server_port, flush=True)
server.serve_forever()
