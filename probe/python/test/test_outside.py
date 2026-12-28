"""What a service asks of other machines: through Spul's proxy, whichever
client asks, or refused. Each check runs in a fresh interpreter, as in
test_install, beside a stand-in for the proxy.

The hosts here end in ``.test``, which no name server knows, and the
addresses are ones kept for documents, so nothing is reached if the probe
lets it go."""

import json
import os
import socket
import ssl
import subprocess
import sys
import textwrap
import threading

import pytest
import trustme

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")

PRELUDE = """
import asyncio, json, os, socket, ssl, sys
sys.path.insert(0, %r)
from spul_probe import _outside

blocked = []
escaped = []

class Probe:
    def blocked(self, host, port):
        blocked.append([host, port])
    def escaped(self, api, detail=None):
        escaped.append(api)

_outside.instrument(Probe(), os.environ)
URL = os.environ.get("URL")
""" % SRC


class Proxy:
    """Spul's proxy for one test: it answers each request in the name of the
    host asked for, and keeps what it was asked."""

    def __init__(self, dir):
        self.asked = []
        self.authority = trustme.CA()
        self.file = str(dir / "trusted.pem")
        self.authority.cert_pem.write_to_path(self.file)
        #: What a library brings of its own, which knows nothing of Spul.
        self.theirs = str(dir / "theirs.pem")
        trustme.CA().cert_pem.write_to_path(self.theirs)
        self.server = socket.create_server(("127.0.0.1", 0))
        self.port = self.server.getsockname()[1]
        threading.Thread(target=self.accept, daemon=True).start()

    def env(self):
        url = "http://127.0.0.1:%d" % self.port
        here = "localhost,127.0.0.1,::1,[::1]"  # As Spul sets it.
        return {
            **{name: url for name in ("HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy")},
            "NO_PROXY": here,
            "no_proxy": here,
            "SSL_CERT_FILE": self.file,
            "THEIRS": self.theirs,
        }

    def accept(self):
        while True:
            try:
                client, _ = self.server.accept()
            except OSError:
                return  # Closed.
            threading.Thread(target=self.serve, args=(client,), daemon=True).start()

    def head(self, client):
        head = b""
        while b"\r\n\r\n" not in head:
            data = client.recv(4096)
            if not data:
                raise ConnectionError("closed")
            head += data
        return head.split(b" ")[:2]

    def serve(self, client):
        asked = "nothing"
        try:
            method, target = (part.decode() for part in self.head(client))
            asked = target
            if method == "CONNECT":
                client.sendall(b"HTTP/1.1 200 Connected\r\n\r\n")
                host, port = target.rsplit(":", 1)
                scheme = "http"
                if client.recv(1, socket.MSG_PEEK) == b"\x16":
                    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
                    self.authority.issue_cert(host).configure_cert(context)
                    client = context.wrap_socket(client, server_side=True)
                    scheme = "https"
                method, path = (part.decode() for part in self.head(client))
                port = "" if port in ("80", "443") else ":" + port
                target = "%s://%s%s%s" % (scheme, host, port, path)
            self.asked.append("%s %s" % (method, target))
            client.sendall(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}")
        except (OSError, ValueError) as e:
            self.asked.append("%s: %s" % (asked, e))
        finally:
            client.close()


@pytest.fixture
def proxy(tmp_path):
    proxy = Proxy(tmp_path)
    yield proxy
    proxy.server.close()


def run(code, env):
    """Runs ``code`` after the prelude; returns the JSON it prints."""
    names = ("SPUL_", "HTTP", "http", "NO_PROXY", "no_proxy", "ALL_PROXY", "all_proxy", "SSL_", "REQUESTS_", "CURL_")
    out = subprocess.run(
        [sys.executable, "-c", PRELUDE + textwrap.dedent(code)],
        capture_output=True,
        text=True,
        timeout=60,
        env={**{k: v for k, v in os.environ.items() if not k.startswith(names)}, **env},
    )
    if out.returncode != 0:
        raise AssertionError("the script failed:\n" + out.stderr)
    return json.loads(out.stdout)


CLIENTS = {
    "urllib": "from urllib.request import urlopen; urlopen(URL).read()",
    "http.client, which follows no variable": """
        import http.client
        parts = URL.split("/")
        Connection = http.client.HTTPSConnection if parts[0] == "https:" else http.client.HTTPConnection
        c = Connection(parts[2])
        c.request("GET", "/" + parts[3])
        c.getresponse().read()
    """,
    "http.client with a proxy of its own": """
        import http.client
        parts = URL.split("/")
        Connection = http.client.HTTPSConnection if parts[0] == "https:" else http.client.HTTPConnection
        c = Connection("proxy.shop.test", 3128)
        c.set_tunnel(parts[2])
        c.request("GET", "/" + parts[3])
        c.getresponse().read()
    """,
    "requests": "import requests; requests.get(URL)",
    "requests with its own settings": """
        import requests
        s = requests.Session()
        s.trust_env = False
        s.verify = os.environ["THEIRS"]
        s.get(URL)
    """,
    "requests with a proxy of its own": """
        import requests
        ours = "http://me:secret@proxy.shop.test:3128"
        s = requests.Session()
        s.trust_env = False
        s.get(URL, proxies={"http": ours, "https": ours}, verify=os.environ["THEIRS"])
    """,
    "urllib3": "import urllib3; urllib3.PoolManager(ca_certs=os.environ['THEIRS'], retries=False).request('GET', URL)",
    "httpx": "import httpx; httpx.get(URL)",
    "httpx with its own settings": """
        import httpx
        verify = ssl.create_default_context(cafile=os.environ["THEIRS"])
        with httpx.Client(trust_env=False, verify=verify) as client:
            client.get(URL)
    """,
    "httpx with a proxy of its own": "import httpx; httpx.get(URL, proxy='http://proxy.shop.test:3128')",
    "urllib with a proxy of its own": """
        import urllib.request
        ours = "http://proxy.shop.test:3128"
        urllib.request.build_opener(urllib.request.ProxyHandler({"http": ours, "https": ours})).open(URL).read()
    """,
    "requests with a proxy of its own that speaks TLS": """
        import requests
        ours = "https://proxy.shop.test:3128"
        requests.get(URL, proxies={"http": ours, "https": ours})
    """,
    "httpx with a proxy of its own that speaks TLS": """
        import httpx
        httpx.get(URL, proxy=httpx.Proxy("https://proxy.shop.test:3128", ssl_context=ssl.create_default_context()))
    """,
    "httpcore with a proxy of its own": """
        import httpcore
        httpcore.ConnectionPool(proxy=httpcore.Proxy("http://proxy.shop.test:3128")).request("GET", URL)
    """,
    "requests on gevent": """
        from gevent import monkey; monkey.patch_all()
        import requests
        requests.get(URL, verify=os.environ["THEIRS"])
    """,
    "requests on eventlet": """
        import eventlet; eventlet.monkey_patch()
        import requests
        requests.get(URL, verify=os.environ["THEIRS"])
    """,
    "httpx, async": """
        import httpx
        async def main():
            async with httpx.AsyncClient(trust_env=False) as client:
                await client.get(URL)
        asyncio.run(main())
    """,
    "httpx on uvloop": """
        import httpx, uvloop
        async def main():
            async with httpx.AsyncClient(trust_env=False) as client:
                await client.get(URL)
        uvloop.run(main())
    """,
    "aiohttp, which follows no variable": """
        import aiohttp
        async def main():
            async with aiohttp.ClientSession() as session, session.get(URL) as answer:
                await answer.read()
        asyncio.run(main())
    """,
    "aiohttp with its own settings": """
        import aiohttp
        async def main():
            connector = aiohttp.TCPConnector(ssl=ssl.create_default_context(cafile=os.environ["THEIRS"]))
            async with aiohttp.ClientSession(connector=connector, proxy="http://proxy.shop.test:3128") as session:
                async with session.get(URL) as answer:
                    await answer.read()
        asyncio.run(main())
    """,
}


@pytest.mark.parametrize("url", ["https://api.shop.test/a", "http://api.shop.test:8025/a"])
@pytest.mark.parametrize("client", CLIENTS)
def test_a_client_asks_the_proxy(client, url, proxy):
    for library in ("uvloop", "gevent", "eventlet"):
        if library in client:
            pytest.importorskip(library)
    blocked = run(textwrap.dedent(CLIENTS[client]) + "\nprint(json.dumps(blocked))", {**proxy.env(), "URL": url})
    assert (proxy.asked, blocked) == (["GET " + url], [])


def test_stripe_which_brings_its_own_certificates_asks_the_proxy(proxy):
    blocked = run(
        """
        import stripe
        try:
            stripe.StripeClient("sk_test_1", max_network_retries=0, base_addresses={"api": "https://api.pay.test"}).v1.balance.retrieve()
        finally:
            print(json.dumps(blocked))
        """,
        proxy.env(),
    )
    assert (proxy.asked, blocked) == (["GET https://api.pay.test/v1/balance"], [])


ATTEMPT = """
said = []
def attempt(connect):
    try:
        made = connect()
        said.append("connected")
        if hasattr(made, "close"): made.close()
    except OSError as e:
        said.append(e.strerror if isinstance(e, ConnectionRefusedError) else repr(e))

async def attempt_async(connecting):
    try:
        await connecting
        said.append("connected")
    except OSError as e:
        said.append(e.strerror if isinstance(e, ConnectionRefusedError) else repr(e))
"""

NAME = ["smtp.shop.test", 587]
ADDRESS = ["192.0.2.1", 25]


def refusal(at):
    return "Spul refused a connection to %s:%d: a test reaches other machines only by HTTP, which its world answers" % tuple(at)


@pytest.mark.parametrize("sockets", ["", "gevent", "eventlet"])
def test_any_other_connection_is_refused_each_time(sockets, proxy):
    if sockets:
        pytest.importorskip(sockets)
    patch = {"gevent": "from gevent import monkey; monkey.patch_all()", "eventlet": "import eventlet; eventlet.monkey_patch()"}
    said, blocked = run(
        patch.get(sockets, "")
        + ATTEMPT
        + """
import smtplib
attempt(lambda: socket.create_connection(("smtp.shop.test", 587)))
attempt(lambda: smtplib.SMTP("smtp.shop.test", 587))
attempt(lambda: smtplib.SMTP_SSL("smtp.shop.test", 587))
attempt(lambda: socket.socket().connect(("smtp.shop.test", 587)))
attempt(lambda: socket.create_connection(("192.0.2.1", 25), 1))
attempt(lambda: socket.socket().connect(("192.0.2.1", 25)))
said.append(socket.socket().connect_ex(("192.0.2.1", 25)) == __import__("errno").ECONNREFUSED)
print(json.dumps([said, blocked]))
""",
        proxy.env(),
    )
    assert blocked == [NAME] * 4 + [ADDRESS] * 3
    assert said == [refusal(NAME)] * 4 + [refusal(ADDRESS)] * 2 + [True]
    assert proxy.asked == []


@pytest.mark.parametrize("loop", ["asyncio", "uvloop"])
def test_any_other_connection_of_a_loop_is_refused(loop, proxy):
    pytest.importorskip(loop)
    said, blocked = run(
        ATTEMPT
        + """
import anyio, %s as runner
async def main():
    loop = asyncio.get_running_loop()
    await attempt_async(asyncio.open_connection("smtp.shop.test", 587))
    await attempt_async(asyncio.open_connection("smtp.shop.test", 587, ssl=True))
    await attempt_async(asyncio.open_connection("192.0.2.1", 25))
    await attempt_async(anyio.connect_tcp("smtp.shop.test", 587))
    sock = socket.socket()
    sock.setblocking(False)
    await attempt_async(loop.sock_connect(sock, ("192.0.2.1", 25)))
    server = await asyncio.start_server(lambda r, w: w.close(), "127.0.0.1", 0)
    port = server.sockets[0].getsockname()[1]
    await attempt_async(asyncio.open_connection("localhost", port))
    await attempt_async(asyncio.open_connection("127.0.0.1", port))
    sock = socket.socket()
    sock.setblocking(False)
    await attempt_async(loop.sock_connect(sock, ("127.0.0.1", port)))
runner.run(main())
print(json.dumps([said, blocked]))
"""
        % loop,
        proxy.env(),
    )
    assert blocked == [NAME, NAME, ADDRESS, NAME, ADDRESS]
    assert said == [refusal(at) for at in blocked] + ["connected"] * 3


def test_this_machine_is_reached_as_ever(proxy):
    said, blocked = run(
        ATTEMPT
        + """
import http.client, tempfile
here = int(os.environ["HTTP_PROXY"].rsplit(":", 1)[1])
for host in ("localhost", "127.0.0.1"):
    attempt(lambda: socket.create_connection((host, here)))
server = socket.create_server((socket.gethostbyname(socket.gethostname()), 0))
attempt(lambda: socket.create_connection(server.getsockname()))
# Which sends nothing: it is how a program finds out its own address.
try:
    socket.socket(socket.AF_INET, socket.SOCK_DGRAM).connect(("192.0.2.1", 9))
except OSError as e:
    assert "Spul" not in str(e)
if hasattr(socket, "AF_UNIX"):
    with tempfile.TemporaryDirectory() as dir:
        server = socket.socket(socket.AF_UNIX)
        server.bind(dir + "/s")
        server.listen()
        attempt(lambda: socket.socket(socket.AF_UNIX).connect(dir + "/s"))
else:
    said.append("connected")
# To look an address up is not to connect to it.
assert socket.getaddrinfo("192.0.2.1", 25)
print(json.dumps([said, blocked]))
""",
        proxy.env(),
    )
    assert (said, blocked) == (["connected"] * 4, [])


def test_a_name_looked_up_by_itself_is_not_refused(proxy):
    said = run(
        """
        for look in (
            lambda: socket.getaddrinfo("api.shop.invalid", None),
            lambda: socket.gethostbyname("api.shop.invalid"),
            # Which only says whether it is an address.
            lambda: socket.getaddrinfo("api.shop.invalid", 443, flags=socket.AI_NUMERICHOST),
        ):
            try:
                look()
            except socket.gaierror:
                pass
        socket.gethostbyname("localhost")
        print(json.dumps([blocked, escaped]))
        """,
        proxy.env(),
    )
    assert said == [[], ["socket.getaddrinfo"] * 2]


def test_whose_machine_a_host_is():
    hosts = ["", "LOCALHOST.", "a.localhost", "127.1.2.3", "[::1]", "::", "0.0.0.0", "::ffff:127.0.0.1", socket.gethostname()]
    away = ["localhost.shop.test", "192.0.2.1", "::ffff:192.0.2.1", "2001:db8::1", "fe80::1%nowhere"]
    here = run("print(json.dumps([_outside.is_here(host) for host in %r]))" % (hosts + away), {})
    assert here == [True] * len(hosts) + [False] * len(away)


def test_a_client_asks_this_machine_itself(proxy):
    blocked = run(
        """
        import threading, urllib.request
        from http.server import BaseHTTPRequestHandler, HTTPServer
        import aiohttp, httpx, requests, urllib3
        class Here(BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.send_header("content-length", "4")
                self.end_headers()
                self.wfile.write(b"here")
            def log_message(self, *args): pass
        server = HTTPServer(("0.0.0.0", 0), Here)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        async def ask(url, **settings):
            async with aiohttp.ClientSession(**settings) as session, session.get(url) as answer:
                assert await answer.text() == "here"
        own = socket.gethostname()
        for host in ("localhost", own, socket.gethostbyname(own)):
            url = "http://%s:%d/" % (host, server.server_port)
            assert requests.get(url).text == httpx.get(url).text == "here"
            assert urllib.request.urlopen(url).read() == b"here"
            assert urllib3.PoolManager().request("GET", url).data == b"here"
            asyncio.run(ask(url))
            asyncio.run(ask(url, trust_env=True))
        print(json.dumps(blocked))
        """,
        proxy.env(),
    )
    assert (proxy.asked, blocked) == ([], [])


# Windows has one variable for both spellings.
@pytest.mark.parametrize("env", [{"SPUL_OUTSIDE": "open"}, {"HTTPS_PROXY": "", "https_proxy": ""}])
def test_nothing_is_refused_in_an_open_world_or_with_no_proxy(env, proxy):
    said, blocked = run(
        ATTEMPT
        + """
assert not hasattr(socket.socket.connect, "__code__")
attempt(lambda: socket.create_connection(("smtp.shop.invalid", 587)))
print(json.dumps([said, blocked]))
""",
        {**proxy.env(), **env},
    )
    assert blocked == []
    assert "Spul" not in said[0]


def test_httpx_makes_its_clients_in_an_open_world(proxy):
    code = """
        import httpx
        httpx.Client().close()
        print(json.dumps(os.environ["NO_PROXY"]))
    """
    assert run(code, {**proxy.env(), "SPUL_OUTSIDE": "open"}) == "localhost,127.0.0.1,::1"


def test_a_no_proxy_of_the_services_own_is_kept(proxy):
    code = """
        import urllib.request
        print(json.dumps(bool(urllib.request.proxy_bypass("internal.shop.test"))))
    """
    assert run(code, {"NO_PROXY": "internal.shop.test"}) is True
