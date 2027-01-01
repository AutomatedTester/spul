"""The shop of shop.mjs on FastAPI and PyMongo's async client, or (``threads``)
on its other client, in plain functions that FastAPI runs on threads. It
knows nothing of Spul."""

import asyncio
import contextvars
import multiprocessing
import os
import random
import select
import socket
import sys
import threading
import time

import uvicorn
from bson import ObjectId
from fastapi import Body, FastAPI
from pymongo import AsyncMongoClient, InsertOne, MongoClient, UpdateOne, WriteConcern
from pymongo.errors import BulkWriteError, OperationFailure, ServerSelectionTimeoutError

URI = os.environ["MONGODB_URI"]
app = FastAPI()


def wait_for(seconds):
    """Waits for real, as no timer of a service under Spul does."""
    # Windows waits for a socket or not at all, and nobody writes to this one.
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as quiet:
        quiet.bind(("127.0.0.1", 0))
        select.select([quiet], [], [], seconds)


def put_id(ids):
    ids.put(str(ObjectId()))


@app.post("/spawned")
def spawned():
    """The ids that two processes of the service's own make."""
    spawn = multiprocessing.get_context("spawn")
    ids = spawn.Queue()
    for _ in range(2):
        spawn.Process(target=put_id, args=[ids]).start()
    return [ids.get(), ids.get()]


@app.post("/random")
def drawn():
    return random.random()


def shown(id):
    return {"id": str(id), "made": id.generation_time.isoformat()}


def on_async():
    client = AsyncMongoClient(URI, maxPoolSize=5)
    narrow = AsyncMongoClient(URI, maxPoolSize=1)
    db = client.get_default_database()
    orders, lines = db.orders, db.lines
    kept, seen = set(), []

    def background(coroutine):
        task = asyncio.get_running_loop().create_task(coroutine)
        kept.add(task)
        task.add_done_callback(kept.discard)
        return task

    @app.post("/orders")
    async def place(body: dict = Body()):
        return shown((await orders.insert_one({"customer": body["customer"], "total": 7})).inserted_id)

    @app.post("/find")
    async def find(body: dict = Body()):
        size = body.get("options", {}).get("batchSize", 0)
        return len(await orders.find(body["filter"], batch_size=size).to_list())

    @app.post("/reads")
    async def reads():
        groups = [{"$match": {"customer": "ada"}}, {"$group": {"_id": "$total", "n": {"$sum": 1}}}, {"$sort": {"n": 1}}]
        return [
            await orders.count_documents({"total": {"$gt": 1}}),
            await orders.estimated_document_count(),
            await orders.distinct("customer", {"total": 7}),
            len(await (await orders.aggregate(groups)).to_list()),
        ]

    @app.post("/writes")
    async def writes():
        await orders.insert_many([{"_id": 1}, {"_id": 2}])
        await orders.update_many({"_id": {"$in": [1, 2]}}, {"$set": {"status": "4111"}})
        await orders.update_one({"_id": 3}, {"$set": {"status": "new"}}, upsert=True)
        await orders.find_one_and_update({"_id": 9}, {"$set": {"status": "none"}})
        await orders.find_one_and_delete({"_id": 3})
        change = {"$set": {"a": 1}}
        await orders.bulk_write([UpdateOne({"_id": 1}, change), UpdateOne({"status": "4111", "_id": 2}, change)])
        await orders.delete_many({"$or": [{"_id": 1}, {"_id": 2}]})

    @app.post("/unheard")
    async def unheard():
        await orders.with_options(write_concern=WriteConcern(w=0)).insert_one({"total": 1})

    @app.post("/bulk")
    async def bulk():
        insert = [InsertOne({"secret": 1}, namespace="%s.%s" % (db.name, name)) for name in ("orders", "lines", "orders")]
        await client.bulk_write(insert)

    @app.post("/fails")
    async def fails():
        codes = []
        await orders.insert_one({"_id": 1})
        for wrong in (orders.insert_one({"_id": 1}), orders.find({"$no": 1}).to_list(), orders.insert_many([{"_id": 2}, {"_id": 1}])):
            try:
                await wrong
            except BulkWriteError as error:
                codes.append(error.details["writeErrors"][0]["code"])
            except OperationFailure as error:
                codes.append(error.code)
        return codes

    @app.post("/pay")
    async def pay(body: dict = Body()):
        async with client.start_session() as session:

            async def both(session):
                await orders.insert_one({"total": 1}, session=session)
                await lines.insert_one({"sku": "cup"}, session=session)
                if body.get("stop"):
                    await session.abort_transaction()

            await session.with_transaction(both)
        return await orders.count_documents({})

    @app.post("/narrow")
    async def one(body: dict = Body()):
        return await narrow.get_default_database()["c%d" % body["n"]].find_one({"n": body["n"]})

    @app.post("/gives-up")
    async def gives_up():
        """One gives up before there is a connection for it, one once its
        command is sent."""
        c = narrow.get_default_database().c
        await c.find_one({"n": 0})
        first = background(c.find_one({"n": 1}))
        await asyncio.to_thread(wait_for, 0.05)
        second = background(c.find_one({"n": 2}))
        await asyncio.to_thread(wait_for, 0.05)
        for task in (second, first):
            task.cancel()
        third = background(db.command("dbStats"))
        await asyncio.to_thread(wait_for, 0.05)
        third.cancel()
        return [type(error).__name__ for error in await asyncio.gather(first, second, third, return_exceptions=True)]

    @app.post("/closes")
    async def closes():
        brief = AsyncMongoClient(URI)
        asked = [background(brief.get_default_database().c.find_one({"n": n})) for n in range(3)]
        await asyncio.to_thread(wait_for, 0.02)
        await brief.close()
        await asyncio.gather(*asked, return_exceptions=True)

    @app.post("/raw")
    async def raw():
        return len([batch async for batch in orders.find_raw_batches({}, batch_size=2)])

    @app.post("/nowhere")
    async def nowhere():
        away = AsyncMongoClient("mongodb://127.0.0.1:1", serverSelectionTimeoutMS=300, heartbeatFrequencyMS=500)

        async def work():
            try:
                await away.shop.orders.find_one({"n": 1})
            except ServerSelectionTimeoutError:
                kept.add(away)

        background(work())

    @app.post("/user")
    async def user():
        return {"ok": (await db.command("dropUser", "ada"))["ok"]}

    @app.post("/pays-later")
    async def pays_later():
        async def work():
            async with client.start_session() as session:
                await session.with_transaction(lambda s: orders.insert_one({"total": 1}, session=s))

        background(work())

    @app.post("/watch")
    async def watch():
        stream = await orders.watch(max_await_time_ms=100)

        async def follow():
            async for change in stream:
                seen.append(change["operationType"])

        background(follow())

    @app.post("/seen")
    async def what_was_seen():
        return seen

    @app.post("/later")
    async def later():
        async def work():
            await asyncio.sleep(1)
            for n in range(5):
                await lines.insert_one({"n": n})

        background(work())

    @app.post("/id")
    async def an_id():
        return str(ObjectId())


def on_threads():
    client = MongoClient(URI, maxPoolSize=5)
    narrow = MongoClient(URI, maxPoolSize=1)
    db = client.get_default_database()
    orders, lines = db.orders, db.lines

    @app.post("/orders")
    def place(body: dict = Body()):
        return shown(orders.insert_one({"customer": body["customer"], "total": 7}).inserted_id)

    @app.post("/find")
    def find(body: dict = Body()):
        return len(list(orders.find(body["filter"])))

    @app.post("/narrow")
    def one(body: dict = Body()):
        return narrow.get_default_database()["c%d" % body["n"]].find_one({"n": body["n"]})

    @app.post("/pays-later")
    def pays_later():
        def work():
            with client.start_session() as session:
                session.with_transaction(lambda s: orders.insert_one({"total": 1}, session=s))

        threading.Thread(target=contextvars.copy_context().run, args=[work]).start()

    @app.post("/later")
    def later():
        def work():
            time.sleep(1)
            for n in range(5):
                lines.insert_one({"n": n})

        threading.Thread(target=work).start()

    @app.post("/id")
    def an_id():
        return str(ObjectId())


on_threads() if "threads" in sys.argv else on_async()


if __name__ == "__main__":
    listening = socket.create_server(("127.0.0.1", int(os.environ.get("PORT", "0"))))
    print("listening %d" % listening.getsockname()[1], flush=True)
    uvicorn.Server(uvicorn.Config(app, log_level="warning")).run(sockets=[listening])
