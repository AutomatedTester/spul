"""The conformance suite's service in Python. Every probe's fixture answers
the same paths the same way (see fixtures/README.md); this one knows
nothing of Spul beyond the optional ``spul_probe`` module.

Requests are served by ``http.server``; ``/later`` waits on an asyncio
timer in a loop of its own, as a service that mixes threads and asyncio
would.
"""

import asyncio
import contextlib
import json
import os
import random
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

import clients

try:
    from spul_probe import declare, job
except ImportError:

    def declare(id, detail=None):
        return lambda: None

    class job:
        def __init__(self, queue, job, id):
            pass

        def queued(self):
            pass

        def cancelled(self):
            pass

        def run(self):
            return contextlib.nullcontext()


loop = asyncio.new_event_loop()
threading.Thread(target=loop.run_forever, daemon=True).start()
declared = {}


def call(target, via):
    """GET ``target`` with urllib, or with http.client when ``via`` says how."""
    if via:
        return clients.get(target, via)
    with urllib.request.urlopen(target) as res:
        return res.read()


async def run_job(j, ms, fail, cancel):
    await asyncio.sleep(ms / 1000)
    if cancel:
        return j.cancelled()
    try:
        with j.run():
            if fail:
                raise RuntimeError("boom")
    except RuntimeError:
        pass


class Handler(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        pass

    def answer(self, status, body, type="text/plain"):
        data = body if isinstance(body, bytes) else body.encode("utf-8")
        self.send_response(status)
        self.send_header("content-type", type)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        url = urlsplit(self.path)
        q = {k: v[0] for k, v in parse_qs(url.query).items()}
        path = url.path
        if path == "/hello":
            return self.answer(200, "hello")
        if path == "/pid":
            return self.answer(200, str(os.getpid()))
        if path == "/status":
            return self.answer(int(q["code"]), "status")
        if path == "/later":
            ms = q.get("ms", "0")
            asyncio.run_coroutine_threadsafe(asyncio.sleep(int(ms) / 1000), loop).result()
            return self.answer(200, "later %s" % ms)
        if path == "/now":
            body = {"now": time.time() * 1000, "monotonic": time.monotonic() * 1000}
            return self.answer(200, json.dumps(body), "application/json")
        if path == "/random":
            return self.answer(200, json.dumps({"random": random.random()}), "application/json")
        if path == "/call":
            return self.answer(200, call(q.get("url", ""), q.get("via")))
        if path == "/connect":
            return self.answer(*clients.connect(q["host"], q["port"]))
        if path == "/job":
            j = job("jobs", "send-receipt", q["id"])
            j.queued()
            self.answer(202, "queued")
            asyncio.run_coroutine_threadsafe(run_job(j, int(q.get("ms", "0")), q.get("fail"), q.get("cancel")), loop)
            return
        if path == "/declare":
            declared[q["id"]] = declare(q["id"])
            return self.answer(200, "declared")
        if path == "/end":
            declared.pop(q["id"], lambda: None)()
            return self.answer(200, "ended")
        return self.answer(404, "no such path")

    def do_POST(self):
        url = urlsplit(self.path)
        q = {k: v[0] for k, v in parse_qs(url.query).items()}
        if url.path != "/call":
            return self.answer(404, "no such path")
        # The URL comes in the body, so the call starts after the body is read.
        target = self.rfile.read(int(self.headers.get("content-length", "0"))).decode("utf-8")
        return self.answer(200, call(target, q.get("via")))


server = ThreadingHTTPServer(("127.0.0.1", int(os.environ.get("PORT", "0"))), Handler)
server.daemon_threads = True
print("listening %d" % server.server_address[1], flush=True)
server.serve_forever()
