from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Thread

import pytest

from returns_api.carrier import Carrier, CarrierUnavailable


@pytest.fixture
def busy():
    """A carrier that answers every request with its `status`, and to come back in an hour."""

    class Busy(BaseHTTPRequestHandler):
        def do_POST(self):
            self.rfile.read(int(self.headers["content-length"]))
            self.server.keys.append(self.headers["idempotency-key"])
            self.send_response(self.server.status)
            self.send_header("retry-after", "3600")
            self.send_header("content-length", "0")
            self.end_headers()

        def log_message(self, *_):
            pass

    with HTTPServer(("127.0.0.1", 0), Busy) as server:
        server.keys = []
        Thread(target=server.serve_forever, daemon=True).start()
        yield server
        server.shutdown()


@pytest.mark.parametrize("status, times", [(429, 3), (500, 3), (503, 3), (520, 3), (422, 1)])
def test_a_busy_carrier_is_asked_again_soon(busy, monkeypatch, status, times):
    slept = []
    monkeypatch.setattr("urllib3.util.retry.time.sleep", slept.append)
    busy.status = status
    with pytest.raises(CarrierUnavailable):
        Carrier(f"http://127.0.0.1:{busy.server_port}", "a-secret").book_label("return-1", "sam@example.com", 1)
    assert busy.keys == ["return-1"] * times
    # The customer is waiting for the answer.
    assert sum(slept) < 5
