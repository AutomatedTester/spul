"""The conformance suite's service in Python on FastAPI: the same paths as
every fixture (see fixtures/README.md), served by uvicorn, with calls made
by ``httpx.AsyncClient`` and, for ``via``, by ``http.client`` in a
plain ``def`` that FastAPI runs on a worker thread, and queries made by
``psycopg``'s async pool. It knows nothing of Spul beyond the optional ``spul_probe``
module.
"""

import asyncio
import contextlib
import os
import random
import socket
import sys
import time
from contextlib import asynccontextmanager
from typing import Annotated

import httpx
import psycopg_pool
import uvicorn
from fastapi import Body, FastAPI, Response
from fastapi.concurrency import run_in_threadpool
from fastapi.responses import PlainTextResponse

sys.path.append(os.path.join(os.path.dirname(__file__), "..", "python"))

import clients  # noqa: E402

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


@asynccontextmanager
async def lifespan(app: FastAPI):
    async with httpx.AsyncClient() as client:
        app.state.client = client
        app.state.pool = None
        if "DATABASE_URL" in os.environ:
            app.state.pool = psycopg_pool.AsyncConnectionPool(os.environ["DATABASE_URL"], open=False)
            await app.state.pool.open()
        yield
        if app.state.pool is not None:
            await app.state.pool.close()


app = FastAPI(lifespan=lifespan, default_response_class=PlainTextResponse)
declared = {}


async def call(target: str, via: str | None) -> Response:
    if via:
        return Response(await run_in_threadpool(clients.get, target, via))
    return Response((await app.state.client.get(target)).content)


@app.get("/hello")
def hello():
    return "hello"


@app.get("/pid")
async def pid():
    return str(os.getpid())


@app.get("/status")
async def status(code: int):
    return PlainTextResponse("status", status_code=code)


@app.get("/later")
async def later(ms: int = 0):
    await asyncio.sleep(ms / 1000)
    return f"later {ms}"


@app.get("/now")
async def now():
    body = f'{{"now": {time.time() * 1000}, "monotonic": {time.monotonic() * 1000}}}'
    return Response(body, media_type="application/json")


@app.get("/random")
async def rand():
    return Response(f'{{"random": {random.random()}}}', media_type="application/json")


@app.get("/call")
async def get_call(url: str = "", via: str | None = None):
    return await call(url, via)


@app.post("/call")
async def post_call(target: Annotated[bytes, Body(media_type="text/plain")], via: str | None = None):
    return await call(target.decode(), via)


@app.get("/connect")
async def connect(host: str, port: int):
    try:
        _, writer = await asyncio.open_connection(host, port)
    except OSError as e:
        return PlainTextResponse(str(e), status_code=502)
    writer.close()
    return "connected"


async def run_job(j, ms: int, fail: bool, cancel: bool):
    await asyncio.sleep(ms / 1000)
    if cancel:
        return j.cancelled()
    with contextlib.suppress(RuntimeError):
        async with j.run():
            if fail:
                raise RuntimeError("boom")


jobs = set()


@app.get("/job", status_code=202)
async def queue_job(id: str, ms: int = 0, fail: bool = False, cancel: bool = False):
    j = job("jobs", "send-receipt", id)
    j.queued()
    task = asyncio.create_task(run_job(j, ms, fail, cancel))
    jobs.add(task)
    task.add_done_callback(jobs.discard)
    return "queued"


@app.get("/declare")
async def declare_work(id: str):
    declared[id] = declare(id)
    return "declared"


@app.get("/end")
async def end_work(id: str):
    declared.pop(id, lambda: None)()
    return "ended"


@app.get("/query")
async def query():
    async with app.state.pool.connection() as conn:
        selected = await conn.execute(
            """SELECT id, name
                 FROM items
                WHERE id > %s""",
            [1],
        )
        updated = await conn.execute(
            """UPDATE items
                  SET name = name
                WHERE id <= %(last)s""",
            {"last": 2},
        )
    body = f'{{"selected": {len(await selected.fetchall())}, "updated": {updated.rowcount}}}'
    return Response(body, media_type="application/json")


@app.get("/sleep")
async def sleep(s: float):
    async with app.state.pool.connection() as conn:
        await conn.execute("SELECT pg_sleep(%s)", [s])
    return "slept"


if __name__ == "__main__":
    listening = socket.create_server(("127.0.0.1", int(os.environ.get("PORT", "0"))))
    print("listening %d" % listening.getsockname()[1], flush=True)
    # psycopg's async connections do not run on the loop uvicorn picks on Windows.
    loop = "asyncio:SelectorEventLoop" if sys.platform == "win32" else "auto"
    uvicorn.Server(uvicorn.Config(app, loop=loop, log_level="warning")).run(sockets=[listening])
