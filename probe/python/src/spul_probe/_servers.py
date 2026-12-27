"""The servers Python web applications run behind: gunicorn, uvicorn,
waitress and Django's development server.

Each calls the application through WSGI or ASGI, so the application is
wrapped where its server loads it, outside the application's own
middleware. A request is work from when the application is called until it
has finished with it, background tasks that run after the response
included, and is recorded answered with its response. A stream of server-sent
events, which stays open, is answered and no longer work once its headers
have gone, and so is a WebSocket once it is accepted.

These servers also wait and look around on timers of their own: gunicorn
kills a worker that has not reported in time, uvicorn looks ten times a
second whether to stop. None of that is the application's time, so it stays
on the real clock (see ``_clock.install``).
"""

from urllib.parse import quote

from . import _http
from ._imports import after_import

#: gunicorn's workers that call the application through WSGI.
_GUNICORN_WSGI = ("gunicorn.workers.sync", "gunicorn.workers.gthread", "gunicorn.workers.base_async")


def instrument(probe):
    """Instruments each server now if it is imported, or as soon as it is."""
    after_import("uvicorn.config", lambda module: _instrument_uvicorn(probe, module))
    after_import("gunicorn.workers.base", lambda module: _instrument_gunicorn(probe, module))
    after_import("gunicorn.workers.gasgi", lambda module: _instrument_gunicorn_asgi(probe, module))
    after_import("waitress.server", lambda module: _instrument_waitress(probe, module))
    after_import("django.core.servers.basehttp", lambda module: _http.instrument_django_server(module))


def _instrument_uvicorn(probe, config):
    load = config.Config.load

    def load_(self):
        load(self)
        # uvicorn puts its root path before the path that was sent.
        self.loaded_app = asgi(probe, self.loaded_app, self.root_path)

    config.Config.load = load_


def _instrument_gunicorn(probe, base):
    Worker = base.Worker
    load_wsgi = Worker.load_wsgi

    def load_wsgi_(self):
        load_wsgi(self)
        # uvicorn's worker loads an ASGI application this way too, and
        # gives it to uvicorn, which has it wrapped.
        if any(c.__module__ in _GUNICORN_WSGI for c in type(self).__mro__):
            self.wsgi = wsgi(probe, self.wsgi)

    Worker.load_wsgi = load_wsgi_


def _instrument_gunicorn_asgi(probe, gasgi):
    Worker = gasgi.ASGIWorker
    load_wsgi = Worker.load_wsgi

    def load_wsgi_(self):
        load_wsgi(self)
        self.asgi = asgi(probe, self.asgi)

    Worker.load_wsgi = load_wsgi_


def _instrument_waitress(probe, server):
    Server = server.BaseWSGIServer
    init = Server.__init__

    def init_(self, application, *args, **kwargs):
        init(self, wsgi(probe, application), *args, **kwargs)

    Server.__init__ = init_


# -- ASGI --------------------------------------------------------------------


def asgi(probe, app, root_path=""):
    """``app``, an ASGI 3 application, with each request it serves work,
    recorded and in its trace, under the path sent, which the server gives
    after ``root_path``."""

    async def served(scope, receive, send):
        if scope["type"] not in ("http", "websocket"):
            return await app(scope, receive, send)
        t = _http.parse_traceparent(_header(scope.get("headers") or (), b"traceparent"))
        request = _http.Served(probe, t, scope.get("method") or "GET", _asgi_path(scope, root_path))
        status = None
        gone = False

        async def receive_():
            nonlocal gone
            message = await receive()
            gone = gone or message["type"].endswith(".disconnect")
            return message

        async def send_(message):
            nonlocal status
            await send(message)
            kind = message["type"]
            if kind == "http.response.start":
                status = message["status"]
                if _http.is_events(_header(message.get("headers") or (), b"content-type")):
                    request.finish(status)
            elif kind == "http.response.body":
                if not message.get("more_body"):
                    request.answered(status)
            elif kind == "http.response.pathsend":
                request.answered(status)
            elif kind == "websocket.accept":
                request.finish(101)
            elif kind == "websocket.http.response.start":
                status = message["status"]
            elif kind == "websocket.close":
                request.answered(403)  # Before it was accepted; after, this does nothing.

        token = _http.trace.set(t)
        try:
            return await app(scope, receive_, send_)
        finally:
            _reset(token)
            # The server answers for an application that ends before it has.
            if status is None and not gone:
                status = 500
            request.finish(status)

    return served


def _header(headers, name):
    """The last value of header ``name`` in an ASGI header list, or ``None``."""
    found = None
    for key, value in headers:
        if bytes(key).lower() == name:
            found = bytes(value).decode("latin-1")
    return found


def _asgi_path(scope, root_path):
    raw = scope.get("raw_path")
    path = raw.decode("latin-1") if raw else quote(scope.get("path") or "/")
    path = path.removeprefix(root_path)
    query = scope.get("query_string") or b""
    return _http.path_of(path + ("?" + query.decode("latin-1") if query else ""))


# -- WSGI --------------------------------------------------------------------


def wsgi(probe, app):
    """``app``, a WSGI application, with each request it serves work,
    recorded and in its trace."""

    def served(environ, start_response):
        t = _http.parse_traceparent(environ.get("HTTP_TRACEPARENT"))
        request = _http.Served(probe, t, environ.get("REQUEST_METHOD") or "GET", _wsgi_path(environ))
        token = _http.trace.set(t)
        status = None

        def start(line, headers, exc_info=None):
            nonlocal status
            write = start_response(line, headers, exc_info) if exc_info else start_response(line, headers)
            status = int(line.split(None, 1)[0])
            if _http.is_events(next((v for k, v in headers if k.lower() == "content-type"), None)):
                request.finish(status)
            return write

        def done():
            _reset(token)
            request.finish(status)

        def failed():
            nonlocal status
            status = 500

        try:
            body = app(environ, start)
        except BaseException:
            failed()
            done()
            raise
        wrapper = environ.get("wsgi.file_wrapper")
        if isinstance(wrapper, type) and isinstance(body, wrapper):
            # The server sends the file itself, if this is still its own wrapper.
            close = getattr(body, "close", None)
            try:
                body.close = lambda: _close(close, done)
                return body
            except AttributeError:
                pass
        return (_SizedBody if hasattr(body, "__len__") else _Body)(body, failed, done)

    return served


def _close(close, done):
    try:
        if close is not None:
            close()
    finally:
        done()


class _Body:
    """An application's response body, whose ``close``, which a server calls
    once it has sent it, ends the request."""

    def __init__(self, body, failed, done):
        self._body = body
        self._failed = failed
        self._done = done

    def __iter__(self):
        sent = False
        try:
            for part in self._body:
                sent = sent or bool(part)
                yield part
        except Exception:
            # Until there is a body to send, the server can answer for it.
            if not sent:
                self._failed()
            raise

    def close(self):
        _close(getattr(self._body, "close", None), self._done)


class _SizedBody(_Body):
    """The same, for a body that knows its length, from which a server can
    tell the response's."""

    def __len__(self):
        return len(self._body)


def _wsgi_path(environ):
    raw = environ.get("RAW_URI") or environ.get("REQUEST_URI")
    if raw and raw.startswith("/"):
        return raw
    # The server has decoded the path: quoted again, as latin-1 (PEP 3333).
    path = quote(((environ.get("SCRIPT_NAME") or "") + (environ.get("PATH_INFO") or "")).encode("latin-1"), safe="/%:@!$&'()*+,;=~")
    query = environ.get("QUERY_STRING")
    return _http.path_of(path + ("?" + query if query else ""))


def _reset(token):
    try:
        _http.trace.reset(token)
    except ValueError:
        pass  # A body closed by another thread than the one that began it.
