"""Just enough of a WebSocket client for the probe's one connection to the
daemon: text frames, ping and close, over ``ws://`` or ``wss://``, on the
standard library alone (the service may have no WebSocket package).

Sending is safe from any thread. Reading happens on one thread: the
handshake's, then the probe's reader thread.
"""

import base64
import collections
import hashlib
import os
import socket
import ssl
import struct
import threading
from urllib.parse import urlsplit

_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


class Closed(Exception):
    """The connection has closed; ``args[0]`` says why."""


class Socket:
    def __init__(self, sock, rest=b""):
        self._sock = sock
        self._buffer = rest
        # Reentrant, as the collector can drop a cursor, whose query is then
        # recorded, while this thread sends something else.
        self._send_lock = threading.RLock()
        self._waiting = collections.deque()
        self._sending = False
        self.closed = False
        self.reason = ""

    def send(self, text):
        data = _frame(0x1, text.encode("utf-8"))
        with self._send_lock:
            self._waiting.append(data)
            if self._sending:
                return
            self._sending = True
            try:
                while self._waiting and not self.closed:
                    self._sock.sendall(self._waiting.popleft())
            except OSError as e:
                self._finish(str(e))
            finally:
                self._sending = False

    def close(self, reason="closed by the probe"):
        with self._send_lock:
            if self.closed:
                return
            try:
                self._sock.sendall(_frame(0x8, b""))
            except OSError:
                pass
        self._finish(reason)

    def drop(self):
        """Forgets the connection without a close frame: in a forked child,
        whose copy of the socket belongs to the parent."""
        self.closed = True
        self.reason = "forked"
        try:
            self._sock.close()
        except OSError:
            pass

    def fileno(self):
        return self._sock.fileno()

    def settimeout(self, seconds):
        self._sock.settimeout(seconds)

    def recv(self):
        """The next text message. Raises ``Closed`` once the connection has
        closed, and ``socket.timeout`` past the socket's timeout."""
        fragments = []
        fragmented = 0
        while True:
            fin, opcode, payload = self._read_frame()
            if opcode == 0x8:
                reason = payload[2:].decode("utf-8", "replace") if len(payload) > 2 else "closed by the daemon"
                with self._send_lock:
                    if not self.closed:
                        try:
                            self._sock.sendall(_frame(0x8, payload[:2]))
                        except OSError:
                            pass
                self._finish(reason)
                raise Closed(reason)
            if opcode == 0x9:
                with self._send_lock:
                    try:
                        self._sock.sendall(_frame(0xA, payload))
                    except OSError:
                        pass
                continue
            if opcode == 0xA:
                continue
            if opcode != 0x0:
                fragmented = opcode
                fragments = []
            # Text only: the daemon sends no binary messages.
            if fragmented == 0x1:
                fragments.append(payload)
            if fin:
                done, fragmented = fragmented, 0
                if done == 0x1:
                    return b"".join(fragments).decode("utf-8")

    def _read_exact(self, n):
        while len(self._buffer) < n:
            try:
                chunk = self._sock.recv(65536)
            except socket.timeout:
                raise
            except OSError as e:
                self._finish(str(e))
                raise Closed(str(e))
            if not chunk:
                self._finish("the connection closed")
                raise Closed("the connection closed")
            self._buffer += chunk
        out, self._buffer = self._buffer[:n], self._buffer[n:]
        return out

    def _read_frame(self):
        b0, b1 = self._read_exact(2)
        length = b1 & 0x7F
        if length == 126:
            (length,) = struct.unpack(">H", self._read_exact(2))
        elif length == 127:
            (length,) = struct.unpack(">Q", self._read_exact(8))
        mask = self._read_exact(4) if b1 & 0x80 else None
        payload = self._read_exact(length)
        if mask:
            payload = _mask(payload, mask)
        return bool(b0 & 0x80), b0 & 0x0F, payload

    def _finish(self, reason):
        if self.closed:
            return
        self.closed = True
        self.reason = reason
        try:
            self._sock.close()
        except OSError:
            pass


def connect(url, timeout):
    """Opens a WebSocket to ``url``; raises ``OSError`` or ``Closed`` when the
    connection or the handshake fails, or takes longer than ``timeout``."""
    parts = urlsplit(url)
    if parts.scheme not in ("ws", "wss"):
        raise OSError("not a WebSocket URL: %s" % url)
    secure = parts.scheme == "wss"
    host = parts.hostname or "localhost"
    port = parts.port or (443 if secure else 80)
    sock = socket.create_connection((host, port), timeout=timeout)
    # Or a message waits up to 40 ms for the daemon to acknowledge the last.
    sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    if secure:
        sock = ssl.create_default_context().wrap_socket(sock, server_hostname=host)
    key = base64.b64encode(os.urandom(16)).decode("ascii")
    path = (parts.path or "/") + ("?" + parts.query if parts.query else "")
    netloc = parts.netloc.rsplit("@", 1)[-1]
    sock.sendall(
        (
            "GET %s HTTP/1.1\r\nHost: %s\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
            "Sec-WebSocket-Key: %s\r\nSec-WebSocket-Version: 13\r\n\r\n" % (path, netloc, key)
        ).encode("latin-1")
    )
    head = b""
    while b"\r\n\r\n" not in head:
        chunk = sock.recv(4096)
        if not chunk:
            sock.close()
            raise Closed("%s closed the connection before the handshake" % url)
        head += chunk
    head, rest = head.split(b"\r\n\r\n", 1)
    lines = head.decode("latin-1").split("\r\n")
    if not lines[0].startswith("HTTP/1.1 101"):
        sock.close()
        raise Closed("the daemon refused the probe: %s" % lines[0])
    expected = base64.b64encode(hashlib.sha1((key + _GUID).encode("ascii")).digest()).decode("ascii")
    accept = next((l.split(":", 1)[1].strip() for l in lines if l.lower().startswith("sec-websocket-accept:")), None)
    if accept != expected:
        sock.close()
        raise Closed("the daemon's handshake has the wrong Sec-WebSocket-Accept")
    return Socket(sock, rest)


def _frame(opcode, payload):
    """A client frame: always masked, always final."""
    length = len(payload)
    if length < 126:
        head = struct.pack(">BB", 0x80 | opcode, 0x80 | length)
    elif length < 65536:
        head = struct.pack(">BBH", 0x80 | opcode, 0x80 | 126, length)
    else:
        head = struct.pack(">BBQ", 0x80 | opcode, 0x80 | 127, length)
    mask = os.urandom(4)
    return head + mask + _mask(payload, mask)


def _mask(payload, mask):
    """XORs ``payload`` with the repeated 4-byte ``mask``, as one integer."""
    n = len(payload)
    if not n:
        return b""
    key = (mask * (n // 4 + 1))[:n]
    return (int.from_bytes(payload, "big") ^ int.from_bytes(key, "big")).to_bytes(n, "big")
