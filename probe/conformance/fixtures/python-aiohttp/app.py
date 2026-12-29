"""The conformance suite's service in Python on aiohttp: the same paths as
every fixture (see fixtures/README.md), served by ``aiohttp.web``, with
calls made by ``aiohttp.ClientSession`` and, for ``via``, by
``http.client`` on a worker thread (``asyncio.to_thread``, which keeps the
request's context), and queries made by ``asyncpg``. It knows nothing of
Spul beyond the optional ``spul_probe`` module.
"""

import asyncio
import contextlib
import json
import os
import random
import sys
import time

import asyncpg
from aiohttp import ClientSession, web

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


declared = {}
pool = None


async def call(target, via):
    if via:
        return await asyncio.to_thread(clients.get, target, via)
    async with ClientSession() as session:
        async with session.get(target) as res:
            return await res.read()


async def hello(request):
    return web.Response(text="hello")


async def pid(request):
    return web.Response(text=str(os.getpid()))


async def status(request):
    return web.Response(status=int(request.query["code"]), text="status")


async def later(request):
    ms = request.query.get("ms", "0")
    await asyncio.sleep(int(ms) / 1000)
    return web.Response(text="later %s" % ms)


async def now(request):
    return web.json_response({"now": time.time() * 1000, "monotonic": time.monotonic() * 1000})


async def rand(request):
    return web.json_response({"random": random.random()})


async def get_call(request):
    return web.Response(body=await call(request.query.get("url", ""), request.query.get("via")))


async def post_call(request):
    # The URL comes in the body, so the call starts after the body is read.
    target = await request.text()
    return web.Response(body=await call(target, request.query.get("via")))


async def connect(request):
    try:
        _, writer = await asyncio.open_connection(request.query["host"], int(request.query["port"]))
    except OSError as e:
        return web.Response(status=502, text=str(e))
    writer.close()
    return web.Response(text="connected")


async def run_job(j, ms, fail, cancel):
    await asyncio.sleep(ms / 1000)
    if cancel:
        return j.cancelled()
    try:
        async with j.run():
            if fail:
                raise RuntimeError("boom")
    except RuntimeError:
        pass


jobs = set()


async def queue_job(request):
    j = job("jobs", "send-receipt", request.query["id"])
    j.queued()
    q = request.query
    task = asyncio.create_task(run_job(j, int(q.get("ms", "0")), q.get("fail"), q.get("cancel")))
    jobs.add(task)
    task.add_done_callback(jobs.discard)
    return web.Response(status=202, text="queued")


async def declare_work(request):
    id = request.query["id"]
    declared[id] = declare(id)
    return web.Response(text="declared")


async def end_work(request):
    declared.pop(request.query["id"], lambda: None)()
    return web.Response(text="ended")


async def database():
    global pool
    if pool is None:
        pool = await asyncpg.create_pool(os.environ["DATABASE_URL"])
    return pool


async def query(request):
    pool = await database()
    selected = await pool.fetch(
        """SELECT id, name
             FROM items
            WHERE id > $1""",
        1,
    )
    status = await pool.execute(
        """UPDATE items
              SET name = name
            WHERE id <= $1""",
        2,
    )
    return web.json_response({"selected": len(selected), "updated": int(status.split()[-1])})


async def sleep(request):
    await (await database()).fetchval("SELECT pg_sleep($1)", float(request.query["s"]))
    return web.Response(text="slept")


async def main():
    app = web.Application()
    app.router.add_get("/hello", hello)
    app.router.add_get("/pid", pid)
    app.router.add_get("/status", status)
    app.router.add_get("/later", later)
    app.router.add_get("/now", now)
    app.router.add_get("/random", rand)
    app.router.add_get("/call", get_call)
    app.router.add_post("/call", post_call)
    app.router.add_get("/connect", connect)
    app.router.add_get("/declare", declare_work)
    app.router.add_get("/end", end_work)
    app.router.add_get("/job", queue_job)
    app.router.add_get("/query", query)
    app.router.add_get("/sleep", sleep)
    runner = web.AppRunner(app, access_log=None)
    await runner.setup()
    site = web.TCPSite(runner, "127.0.0.1", int(os.environ.get("PORT", "0")))
    await site.start()
    print("listening %d" % runner.addresses[0][1], flush=True)
    await asyncio.Event().wait()


asyncio.run(main())
