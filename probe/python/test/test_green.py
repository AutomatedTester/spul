"""The probe's own thread is the system's, in a service whose threads are
gevent's or eventlet's: it was there before they took the place of Python's."""

import json
import os
import socket
import subprocess
import sys

import pytest

from .test_ws import _accept

SRC = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src"))

SERVICE = """
import sys, threading, time
sleep = time.sleep
probe = next(thread for thread in threading.enumerate() if thread.name == "spul-probe")
%s
print("patched", flush=True)
for _ in range(1000):
    if not probe.is_alive():
        break
    sleep(0.01)
print(probe.is_alive(), probe in threading.enumerate())
"""


def _framed(message):
    body = json.dumps(message).encode()
    assert len(body) < 126
    return bytes([0x81, len(body)]) + body


@pytest.mark.parametrize("threads", ["", "gevent", "eventlet"])
def test_the_probe_s_thread_ends_in_silence_once_the_daemon_has_gone(threads):
    if threads:
        pytest.importorskip(threads)
    patch = {"gevent": "from gevent import monkey; monkey.patch_all()", "eventlet": "import eventlet; eventlet.monkey_patch()"}
    with socket.create_server(("127.0.0.1", 0)) as server:
        env = {k: v for k, v in os.environ.items() if not k.startswith("SPUL_")}
        env.update(PYTHONPATH=SRC, SPUL_PROBE_URL="ws://127.0.0.1:%d/" % server.getsockname()[1], SPUL_PROBE_TOKEN="t", SPUL_SERVICE="shop")
        code = SERVICE % patch.get(threads, "")
        service = subprocess.Popen([sys.executable, "-c", code], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
        try:
            server.settimeout(20)
            daemon = _accept(server)
            daemon.sendall(_framed({"type": "welcome", "clock": "real", "now_ms": 0, "seed": 7, "periodic": []}))
            assert service.stdout.readline() == "patched\n"
            daemon.close()
            said, errors = service.communicate(timeout=20)
        finally:
            service.kill()
    assert "KeyError" not in errors, errors
    assert said == "False False\n"
