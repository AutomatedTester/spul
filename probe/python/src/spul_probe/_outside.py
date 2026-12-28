"""What the service asks of other machines (spec/services.md, "Requests to the
outside"). Spul answers for them at an HTTP proxy, which it names in the
variables that most clients follow, with a certificate to trust.

Clients with settings of their own do not follow those: aiohttp unless it is
told to, httpx told not to, one with a proxy or a file of certificates of its
own. So the connections of ``http.client``, urllib3 (and so requests),
httpcore (and so httpx) and aiohttp go through the proxy here, and every TLS
client trusts its certificate.

Any other TCP connection to another machine is refused, and Spul told of it.
A name is refused when it is looked up with the port to connect to, so a name
server is not asked and the outcome is the same with and without one. A name
looked up by itself is, which is reported as escaped.
"""

import _socket
import base64
import errno
import functools
import http.client
import ipaddress
import os
import re
import socket
import ssl
import sys
import threading
import urllib.parse
import urllib.request
import weakref

from ._imports import after_import


class Refused(ConnectionRefusedError):
    """A connection to another machine that the probe refused."""


class Proxy:
    """Spul's proxy, from the variables that name it."""

    def __init__(self, url, certificate=None):
        parts = urllib.parse.urlsplit(url)
        self.url = url
        self.address = (parts.hostname, parts.port or 80)
        #: As PEM.
        self.certificate = certificate
        self._authorization = ""
        if parts.username is not None:
            user = "%s:%s" % (urllib.parse.unquote(parts.username), urllib.parse.unquote(parts.password or ""))
            basic = base64.b64encode(user.encode()).decode("ascii")
            self._authorization = "Proxy-Authorization: Basic %s\r\n" % basic

    def ask(self, host, port):
        """What asks for a tunnel to ``host``."""
        to = "%s:%d" % ("[%s]" % host if ":" in host else host, port)
        return ("CONNECT %s HTTP/1.1\r\nHost: %s\r\n%s\r\n" % (to, to, self._authorization)).encode("utf-8")


def proxy_of(env):
    """Spul's proxy, or ``None`` in an open world, where nothing is refused,
    and where nothing answers for other machines."""
    url = env.get("HTTPS_PROXY")
    if not url or env.get("SPUL_OUTSIDE") == "open":
        return None
    certificate = None
    try:
        with open(env.get("SSL_CERT_FILE") or "", encoding="ascii", errors="replace") as file:
            # Spul's is the first in its file.
            found = re.search(r"-----BEGIN CERTIFICATE-----[^-]+-----END CERTIFICATE-----", file.read())
            certificate = found and found.group()
    except OSError:
        pass  # The client that needs it says so.
    return Proxy(url, certificate)


# -- whose machine -------------------------------------------------------------


def _address(host):
    try:
        address = ipaddress.ip_address(host)
    except ValueError:
        return None
    return getattr(address, "ipv4_mapped", None) or address


def _can_bind(address):
    family = socket.AF_INET6 if address.version == 6 else socket.AF_INET
    try:
        trying = _socket.socket(family, socket.SOCK_DGRAM)
    except OSError:
        return False
    try:
        trying.bind((str(address), 0))
        return True
    except OSError:
        return False
    finally:
        trying.close()


@functools.lru_cache(maxsize=1)
def _binds_anything():
    """Whether this machine is set to bind addresses it does not have."""
    return _can_bind(ipaddress.ip_address("192.0.2.1"))  # Kept for documents.


def _is_ours(address):
    if address.is_loopback or address.is_unspecified:
        return True
    # Only an address of this machine's can be bound to.
    return _can_bind(address) and not _binds_anything()


@functools.lru_cache(maxsize=1)
def _hosts():
    """The names that this machine's own file gives an address."""
    path = "/etc/hosts"
    if sys.platform == "win32":
        path = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), r"System32\drivers\etc\hosts")
    names = {}
    try:
        with open(path, encoding="utf-8", errors="replace") as file:
            for line in file:
                address, *rest = line.split("#", 1)[0].split() or [""]
                for name in rest:
                    names.setdefault(name.lower(), []).append(address)
    except OSError:
        pass
    return names


def is_here(host):
    """Whether a name or an address is this machine's, whose services Spul
    knows by other means. Asks no name server."""
    if host is None:
        return True
    if isinstance(host, (bytes, bytearray)):
        host = host.decode("ascii", "replace")
    name = str(host).strip("[]").rstrip(".").lower()
    if name in ("", "localhost") or name.endswith(".localhost"):
        return True
    address = _address(name)
    if address is not None:
        return _is_ours(address)
    if name == socket.gethostname().lower():
        return True
    addresses = [_address(text) for text in _hosts().get(name, ())]
    return bool(addresses) and all(address is not None and _is_ours(address) for address in addresses)


def _names():
    """The names, and the addresses they have, that are this machine's."""
    names = {socket.gethostname().lower(): None}
    for name, addresses in _hosts().items():
        if is_here(name):
            names[name] = None
            names.update((address, None) for address in addresses)
    try:
        # Its own name's addresses, as its hosts file or its system says.
        names.update((found[4][0], None) for found in _socket.getaddrinfo(socket.gethostname(), None) if is_here(found[4][0]))
    except OSError:
        pass
    return list(names)


# -- refusing ------------------------------------------------------------------


def _port(port):
    """A port's number, or ``None`` when it names none to connect to."""
    if isinstance(port, (bytes, bytearray)):
        port = port.decode("ascii", "replace")
    try:
        number = int(port)
    except (TypeError, ValueError):
        try:
            number = socket.getservbyname(port)
        except (OSError, TypeError):
            return None
    return number if 0 < number < 65536 else None


def _refusal(probe, host, port):
    if isinstance(host, (bytes, bytearray)):
        host = host.decode("ascii", "replace")
    try:
        probe.blocked(str(host), port)
    except Exception:  # noqa: BLE001 - it is refused all the same
        pass
    return Refused(
        errno.ECONNREFUSED,
        "Spul refused a connection to %s:%d: a test reaches other machines only by HTTP, which its world answers"
        % (host, port),
    )


def _wanted(host, port, type, flags):
    """The port, when a lookup of ``host`` is for a connection to another
    machine."""
    if type not in (0, socket.SOCK_STREAM) or flags & (socket.AI_PASSIVE | socket.AI_NUMERICHOST):
        return None
    number = _port(port) if port is not None else None
    # An address is not looked up: to connect to it is refused.
    if number is None or is_here(host) or _address(str(host)) is not None:
        return None
    return number


def _guard_lookups(probe, module):
    """Refuses to look up names of other machines to connect to."""
    getaddrinfo = module.getaddrinfo

    def alone(host):
        if not is_here(host) and _address(str(host)) is None:
            probe.escaped("socket.getaddrinfo", "asks a name server for %s" % host)

    @functools.wraps(getaddrinfo)
    def getaddrinfo_(host, port, family=0, type=0, proto=0, flags=0):
        number = _wanted(host, port, type, flags)
        if number is not None:
            raise _refusal(probe, host, number)
        if not flags & (socket.AI_PASSIVE | socket.AI_NUMERICHOST):
            alone(host)
        return getaddrinfo(host, port, family, type, proto, flags)

    def by_name(lookup):
        @functools.wraps(lookup)
        def lookup_(host):
            alone(host)
            return lookup(host)

        return lookup_

    module.getaddrinfo = getaddrinfo_
    for name in ("gethostbyname", "gethostbyname_ex"):
        if hasattr(module, name):
            setattr(module, name, by_name(getattr(module, name)))


def _refused(probe, sock, address):
    """The error of a connection to another machine, or ``None``."""
    # To connect a datagram socket sends nothing.
    if sock.family not in (socket.AF_INET, socket.AF_INET6) or sock.type != socket.SOCK_STREAM:
        return None
    if not isinstance(address, tuple) or len(address) < 2 or is_here(address[0]):
        return None
    port = _port(address[1])
    return _refusal(probe, address[0], port) if port is not None else None


def _guard_sockets(probe, Socket):
    connect = Socket.connect
    connect_ex = Socket.connect_ex

    def connect_(self, address):
        refused = _refused(probe, self, address)
        if refused is not None:
            raise refused
        return connect(self, address)

    def connect_ex_(self, address):
        refused = _refused(probe, self, address)
        return refused.errno if refused is not None else connect_ex(self, address)

    Socket.connect = connect_
    Socket.connect_ex = connect_ex_


def _instrument_sockets(probe):
    refusal = functools.partial(_refused, probe)
    _guard_sockets(probe, socket.socket)
    _guard_lookups(probe, socket)
    # Whose sockets take the place of Python's.
    after_import("gevent._socket3", lambda module: _guard_sockets(probe, module.socket))
    after_import("gevent.socket", functools.partial(_guard_lookups, probe))
    after_import("eventlet.greenio.base", lambda module: _guard_sockets(probe, module.GreenSocket))
    after_import("eventlet.green.socket", functools.partial(_guard_lookups, probe))

    # Windows' loop connects without the socket's own method.
    def instrument_proactor(module):
        connect = module.IocpProactor.connect

        def connect_(self, conn, address):
            refused = refusal(conn, address)
            if refused is not None:
                raise refused
            return connect(self, conn, address)

        module.IocpProactor.connect = connect_

    if sys.platform == "win32":
        after_import("asyncio.windows_events", instrument_proactor)

    # uvloop looks names up and connects by itself.
    def instrument_uvloop(module):
        Loop = module.Loop
        create_connection = Loop.create_connection
        lookup = Loop.getaddrinfo
        sock_connect = Loop.sock_connect

        async def create_connection_(self, protocol_factory, host=None, port=None, **kwargs):
            number = _port(port) if host is not None else None
            if number is not None and not is_here(host):
                raise _refusal(probe, host, number)
            return await create_connection(self, protocol_factory, host, port, **kwargs)

        async def getaddrinfo_(self, host, port, *, family=0, type=0, proto=0, flags=0):
            number = _wanted(host, port, type, flags)
            if number is not None:
                raise _refusal(probe, host, number)
            return await lookup(self, host, port, family=family, type=type, proto=proto, flags=flags)

        async def sock_connect_(self, sock, address):
            refused = refusal(sock, address)
            if refused is not None:
                raise refused
            return await sock_connect(self, sock, address)

        Loop.create_connection = create_connection_
        Loop.getaddrinfo = getaddrinfo_
        Loop.sock_connect = sock_connect_

    after_import("uvloop", instrument_uvloop)


# -- going through the proxy ---------------------------------------------------


def _answered(head):
    """Whether the proxy's whole answer is in ``head``. Raises when it is not
    a tunnel. The host never speaks first, so nothing follows it."""
    if b"\r\n\r\n" not in head:
        return False
    status = head.split(b"\r\n", 1)[0]
    if not re.match(rb"HTTP/1\.[01] 200\b", status):
        raise ConnectionError("Spul's proxy answered %s" % status.decode("latin-1"))
    return True


def _closed():
    return ConnectionError("Spul's proxy closed the connection")


def _open_tunnel(proxy, sock, host, port):
    """Asks for a tunnel to ``host`` on ``sock``, which is connected to the
    proxy, and returns it."""
    try:
        sock.sendall(proxy.ask(host, port))
        head = b""
        while not _answered(head):
            data = sock.recv(4096)
            if not data:
                raise _closed()
            head += data
        return sock
    except BaseException:
        sock.close()
        raise


def _instrument_http_client(proxy):
    connect = http.client.HTTPConnection.connect
    putrequest = http.client.HTTPConnection.putrequest

    @functools.wraps(putrequest)
    def putrequest_(self, method, url, *args, **kwargs):
        # A request that names its whole URL is one for a proxy.
        self._spul_whole = "://" in str(url).split("?", 1)[0]
        return putrequest(self, method, url, *args, **kwargs)

    @functools.wraps(connect)
    def connect_(self):
        create = getattr(self, "_create_connection", None)
        if create is None or is_here(self.host):
            return connect(self)

        def through(address, *args, **kwargs):
            sock = create(proxy.address, *args, **kwargs)
            # Then the host is a proxy that the application named: Spul's
            # takes its place.
            to_proxy = self._tunnel_host or getattr(self, "_spul_whole", False)
            return sock if to_proxy else _open_tunnel(proxy, sock, *address)

        self._create_connection = through
        try:
            return connect(self)
        finally:
            self._create_connection = create

    http.client.HTTPConnection.connect = connect_
    http.client.HTTPConnection.putrequest = putrequest_


def _instrument_urllib3(proxy, module):
    Connection = module.HTTPConnection
    new_conn = Connection._new_conn

    @functools.wraps(new_conn)
    def _new_conn(self):
        host, port = self._dns_host, self.port
        if is_here(host):
            return new_conn(self)
        self._dns_host, self.port = proxy.address
        try:
            sock = new_conn(self)
        finally:
            self._dns_host, self.port = host, port
        # Its own proxy's place is taken by Spul's.
        return sock if getattr(self, "proxy", None) else _open_tunnel(proxy, sock, host.rstrip("."), port)

    Connection._new_conn = _new_conn


def _instrument_urllib3_proxy(proxy, module):
    """A proxy of the application's own that speaks TLS: Spul's does not."""
    init = module.ProxyManager.__init__

    @functools.wraps(init)
    def __init__(self, proxy_url, *args, **kwargs):
        if str(proxy_url).lower().startswith("https:") and not is_here(urllib.parse.urlsplit(proxy_url).hostname):
            proxy_url = proxy.url
        init(self, proxy_url, *args, **kwargs)

    module.ProxyManager.__init__ = __init__


def _instrument_httpcore_sync(proxy, module):
    connect_tcp = module.SyncBackend.connect_tcp

    @functools.wraps(connect_tcp)
    def connect_tcp_(self, host, port, timeout=None, *args, **kwargs):
        if is_here(host):
            return connect_tcp(self, host, port, timeout, *args, **kwargs)
        stream = connect_tcp(self, *proxy.address, timeout, *args, **kwargs)
        try:
            stream.write(proxy.ask(host, port), timeout)
            head = b""
            while not _answered(head):
                data = stream.read(4096, timeout)
                if not data:
                    raise _closed()
                head += data
            return stream
        except BaseException:
            stream.close()
            raise

    module.SyncBackend.connect_tcp = connect_tcp_


def _instrument_httpcore_async(proxy, Backend):
    connect_tcp = Backend.connect_tcp

    @functools.wraps(connect_tcp)
    async def connect_tcp_(self, host, port, timeout=None, *args, **kwargs):
        if is_here(host):
            return await connect_tcp(self, host, port, timeout, *args, **kwargs)
        stream = await connect_tcp(self, *proxy.address, timeout, *args, **kwargs)
        try:
            await stream.write(proxy.ask(host, port), timeout)
            head = b""
            while not _answered(head):
                data = await stream.read(4096, timeout)
                if not data:
                    raise _closed()
                head += data
            return stream
        except BaseException:
            await stream.aclose()
            raise

    Backend.connect_tcp = connect_tcp_


def _instrument_httpcore_proxy(proxy, *Connections):
    """Connections to a proxy that the application names."""

    def instead(Connection):
        init = Connection.__init__

        @functools.wraps(init)
        def __init__(self, *args, **kwargs):
            origin = kwargs.get("proxy_origin")
            if origin is not None and not is_here(origin.host):
                host, port = proxy.address
                kwargs["proxy_origin"] = type(origin)(scheme=b"http", host=host.encode(), port=port)
                kwargs.pop("proxy_ssl_context", None)
            init(self, *args, **kwargs)

        Connection.__init__ = __init__

    for Connection in Connections:
        instead(Connection)


def _instrument_aiohttp(proxy, module):
    Connector = module.TCPConnector
    connect = Connector.connect

    @functools.wraps(connect)
    async def connect_(self, req, *args, **kwargs):
        if not is_here(req.url.host):
            from yarl import URL

            req.update_proxy(URL(proxy.url), None, None)
        return await connect(self, req, *args, **kwargs)

    Connector.connect = connect_


def _instrument_tls(proxy):
    """Every TLS client trusts the proxy's certificate, also one with
    certificates of its own."""
    trusting = weakref.WeakSet()
    lock = threading.Lock()

    def trust(context):
        with lock:
            if context in trusting:
                return
            trusting.add(context)
        try:
            context.load_verify_locations(cadata=proxy.certificate)
        except (ssl.SSLError, ValueError):
            pass  # Then the connection fails, and says why.

    def trusted(wrap, name):
        @functools.wraps(wrap)
        def wrap_(self, *args, **kwargs):
            if not kwargs.get("server_side") and not (len(args) > name and args[name]):
                trust(self)
            return wrap(self, *args, **kwargs)

        return wrap_

    def instrument_context(Context):
        for name, server_side in (("wrap_socket", 1), ("wrap_bio", 2)):
            if name in vars(Context):
                setattr(Context, name, trusted(getattr(Context, name), server_side))

    instrument_context(ssl.SSLContext)
    after_import("gevent.ssl", lambda module: instrument_context(module.SSLContext))
    after_import("eventlet.green.ssl", lambda module: instrument_context(module.GreenSSLContext))


def _set_no_proxy(env, names=()):
    """Adds ``names`` to the hosts that are asked without a proxy. An address
    in brackets, which is how some languages want it, loses them: httpx makes
    no client at all when it meets one."""
    for name in ("NO_PROXY", "no_proxy"):
        if name not in env and not names:
            continue  # An empty no_proxy would count, and not NO_PROXY.
        given = [host.strip().strip("[]") for host in env.get(name, "").split(",")]
        env[name] = ",".join(dict.fromkeys([*filter(None, given), *names]))


def _instrument_bypass(env):
    """Clients that follow the variables ask this machine itself by all of
    its names, not only by those that the variables say."""
    _set_no_proxy(env, _names())
    proxy_bypass = urllib.request.proxy_bypass

    @functools.wraps(proxy_bypass)
    def proxy_bypass_(host, *args, **kwargs):
        try:
            if is_here(urllib.parse.urlsplit("//" + host).hostname):
                return True
        except ValueError:
            pass
        return proxy_bypass(host, *args, **kwargs)

    urllib.request.proxy_bypass = proxy_bypass_


def instrument(probe, env):
    """Sends the service's requests to other machines through the proxy that
    ``env`` names, and refuses its other connections to them, each of which
    ``probe.blocked(host, port)`` tells of."""
    proxy = proxy_of(env)
    if proxy is None:
        _set_no_proxy(env)
        return
    _instrument_bypass(env)
    _instrument_sockets(probe)
    if proxy.certificate:
        _instrument_tls(proxy)
    _instrument_http_client(proxy)
    after_import("urllib3.connection", functools.partial(_instrument_urllib3, proxy))
    after_import("urllib3.poolmanager", functools.partial(_instrument_urllib3_proxy, proxy))
    after_import("httpcore._backends.sync", functools.partial(_instrument_httpcore_sync, proxy))
    after_import("httpcore._backends.anyio", lambda m: _instrument_httpcore_async(proxy, m.AnyIOBackend))
    after_import("httpcore._backends.trio", lambda m: _instrument_httpcore_async(proxy, m.TrioBackend))
    after_import("httpcore._sync.http_proxy", lambda m: _instrument_httpcore_proxy(proxy, m.ForwardHTTPConnection, m.TunnelHTTPConnection))
    after_import("httpcore._async.http_proxy", lambda m: _instrument_httpcore_proxy(proxy, m.AsyncForwardHTTPConnection, m.AsyncTunnelHTTPConnection))
    after_import("aiohttp.connector", functools.partial(_instrument_aiohttp, proxy))
