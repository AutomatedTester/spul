"""The probe's own connection to the daemon."""

import base64
import hashlib
import os
import socket
import sys
import threading

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src"))

from spul_probe import _ws  # noqa: E402


def _accept(server):
    """Answers one handshake, and keeps the connection open."""
    conn, _ = server.accept()
    request = b""
    while b"\r\n\r\n" not in request:
        request += conn.recv(4096)
    key = next(line.split(b":", 1)[1].strip() for line in request.split(b"\r\n") if line.lower().startswith(b"sec-websocket-key:"))
    accept = base64.b64encode(hashlib.sha1(key + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest())
    conn.sendall(
        b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
        b"Sec-WebSocket-Accept: " + accept + b"\r\n\r\n"
    )
    return conn


def test_a_message_does_not_wait_until_the_last_is_acknowledged():
    # The system waits by default, up to 40 ms: long enough for a worker to
    # say that it ran a job before its sender's word that it was queued.
    kept = []
    with socket.create_server(("127.0.0.1", 0)) as server:
        thread = threading.Thread(target=lambda: kept.append(_accept(server)))
        thread.start()
        ws = _ws.connect("ws://127.0.0.1:%d/" % server.getsockname()[1], 5)
        thread.join()
        try:
            assert ws._sock.getsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY)
        finally:
            ws.close()
            kept[0].close()
