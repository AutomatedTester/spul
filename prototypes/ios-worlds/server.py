"""Two worlds and the real network, as small servers on this machine.

A world is a proxy: it answers each request itself and sends none on. REAL is
what a request reaches when nothing routes it."""

import base64, hashlib, io, re, socket, ssl, struct, subprocess, threading, wave, zlib
from urllib.parse import parse_qs, urlsplit

WIDE = {"A": 1, "B": 2, "REAL": 3}

PAGE = """<!doctype html><title>Page</title><p>A page</p><script>
const found = (k, v) => webkit.messageHandlers.found.postMessage({[k]: v});
const at = (p, n) => p + "?case=" + encodeURIComponent(CASE + ": " + n);
const tell = (k, p) => p.then(v => found(k, v), e => found(k, "error: " + e));
found("page", WORLD);
tell("fetch", fetch(at("/who", "fetch")).then(r => r.text()));
const x = new XMLHttpRequest(); x.open("GET", at("/who", "XHR"));
x.onload = () => found("XHR", x.responseText); x.onerror = () => found("XHR", "error"); x.send();
const i = new Image(); i.onload = () => found("picture", i.naturalWidth); i.onerror = () => found("picture", "error"); i.src = at("/picture.png", "picture");
const w = new WebSocket(location.origin.replace("http", "ws") + at("/socket", "web socket"));
w.onmessage = m => found("web socket", m.data); w.onerror = () => found("web socket", "error");
const k = new Worker(URL.createObjectURL(new Blob([`fetch("${location.origin}${at("/who", "worker")}").then(r => r.text()).then(postMessage, e => postMessage("error: " + e))`])));
k.onmessage = m => found("worker", m.data);
</script>"""


def picture(n):
    part = lambda kind, d: struct.pack(">I", len(d)) + kind + d + struct.pack(">I", zlib.crc32(kind + d))
    return (b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", n, 1, 8, 2, 0, 0, 0))
            + part(b"IDAT", zlib.compress(b"\0" + b"\x20\x80\x20" * n)) + part(b"IEND", b""))


def sound(n):
    to = io.BytesIO()
    with wave.open(to, "wb") as w:
        w.setparams((1, 2, 8000, 0, "NONE", ""))
        w.writeframes(b"\0\0" * 8000 * n)
    return to.getvalue()


def certificate(out, name, host):
    """A certificate authority of its own, and the host's certificate from it."""
    ssl_ = lambda *a: subprocess.run(["openssl", *map(str, a)], check=True, capture_output=True)
    ca, key, leaf = out / f"{name}-ca.pem", out / f"{name}.key", out / f"{name}.pem"
    ssl_("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", out / f"{name}-ca.key", "-out", ca, "-days", 30,
         "-subj", f"/CN=World {name}", "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign")
    ssl_("req", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", out / f"{name}.csr", "-subj", f"/CN={host}")
    (out / f"{name}.ext").write_text(f"subjectAltName=DNS:{host}\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n")
    ssl_("x509", "-req", "-in", out / f"{name}.csr", "-CA", ca, "-CAkey", out / f"{name}-ca.key", "-CAcreateserial",
         "-days", 30, "-extfile", out / f"{name}.ext", "-out", leaf)
    return ca, leaf, key


class Server:
    def __init__(self, name, tls=None):
        self.name, self.seen = name, []
        self.tls = None
        if tls:
            self.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            self.tls.load_cert_chain(*tls)

    def listen(self, how):
        s = socket.create_server(("127.0.0.1", 0), backlog=128)
        threading.Thread(target=self.accept, args=(s, how), daemon=True).start()
        return s.getsockname()[1]

    def datagrams(self, port):
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.bind(("127.0.0.1", port))

        def loop():
            while True:
                _, who = s.recvfrom(2048)
                self.seen.append("datagram")
                s.sendto(self.name.encode(), who)
        threading.Thread(target=loop, daemon=True).start()

    def accept(self, s, how):
        while True:
            c, _ = s.accept()
            threading.Thread(target=self.serve, args=(c, how), daemon=True).start()

    def serve(self, c, how):
        try:
            c.settimeout(60)
            if how == "tls":
                c = self.tls.wrap_socket(c, server_side=True)
            f = c.makefile("rwb")
            while head := self.head(f):
                method, target, headers = head
                if method == "CONNECT":
                    f.write(b"HTTP/1.1 200 OK\r\n\r\n")
                    f.flush()
                    first = c.recv(1, socket.MSG_PEEK)
                    if first == b"\x16":
                        c = self.tls.wrap_socket(c, server_side=True)
                    f = c.makefile("rwb")
                    continue
                if not self.answer(f, target, headers):
                    break
        except (OSError, ValueError) as e:
            self.seen.append(f"broke off: {type(e).__name__} {getattr(e, 'reason', e)}")
        finally:
            c.close()

    def head(self, f):
        first = f.readline().decode("latin-1").split()
        if len(first) < 3:
            return None
        headers = {}
        while (line := f.readline().strip()):
            k, _, v = line.decode("latin-1").partition(":")
            headers[k.lower()] = v.strip()
        return first[0], first[1], headers

    def answer(self, f, target, headers):
        u = urlsplit(target)
        case = parse_qs(u.query).get("case", ["?"])[0]
        self.seen.append(case)
        if u.path == "/socket":
            key = headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
            accept = base64.b64encode(hashlib.sha1(key.encode()).digest()).decode()
            f.write(f"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n".encode())
            f.write(bytes([0x81, len(self.name)]) + self.name.encode())
            f.flush()
            f.read(2)
            return False
        n = WIDE[self.name]
        kind, body = {
            "/picture.png": ("image/png", picture(n)), "/sound.wav": ("audio/wav", sound(n)),
            "/page": ("text/html", PAGE.replace("CASE", repr(case)).replace("WORLD", repr(self.name)).encode()),
        }.get(u.path, ("text/plain", self.name.encode()))
        status, more = "200 OK", ""
        if m := re.match(r"bytes=(\d+)-(\d*)", headers.get("range", "")):
            a, b = int(m[1]), min(int(m[2] or len(body)), len(body) - 1)
            status, more = "206 Partial Content", f"Content-Range: bytes {a}-{b}/{len(body)}\r\n"
            body = body[a:b + 1]
        close = headers.get("connection", "").lower() == "close"
        f.write(f"HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {len(body)}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\n"
                f"{more}Connection: {'close' if close else 'keep-alive'}\r\n\r\n".encode() + body)
        f.flush()
        return not close
