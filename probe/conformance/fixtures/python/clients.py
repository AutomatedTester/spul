"""What the Python fixtures share: requests with the lower-level client of
the standard library, and connections that are no HTTP.
"""

import http.client
import os
import socket
import ssl
from urllib.parse import urlsplit


def get(target, via):
    """GET ``target`` with ``http.client``: as anyone would, or, when ``via``
    is ``own``, trusting only the certificate in the file ``OTHER_CA``."""
    parts = urlsplit(target)
    if parts.scheme == "https":
        context = ssl.create_default_context(cafile=os.environ["OTHER_CA"]) if via == "own" else None
        conn = http.client.HTTPSConnection(parts.hostname, parts.port, context=context)
    else:
        conn = http.client.HTTPConnection(parts.hostname, parts.port)
    try:
        conn.request("GET", parts.path or "/")
        return conn.getresponse().read()
    finally:
        conn.close()


def connect(host, port):
    """The status and the text that ``/connect`` answers with."""
    try:
        socket.create_connection((host, int(port)), timeout=10).close()
    except OSError as e:
        return 502, str(e)
    return 200, "connected"
