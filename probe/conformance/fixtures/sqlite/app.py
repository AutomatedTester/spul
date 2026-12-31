"""The notes of app.mjs in Python, through the library that STORE names. It
knows nothing of Spul."""

import asyncio
import inspect
import os
import sqlite3

from aiohttp import web

READ = "SELECT value FROM json_each('[1, 2, 3]')"


class Sqlite3:
    def __init__(self, path):
        self.path = path
        self.db = sqlite3.connect(path, isolation_level=None)
        self.db.row_factory = sqlite3.Row
        self.db.execute("PRAGMA journal_mode = WAL")

    def all(self, sql, *values):
        return [dict(row) for row in self.db.execute(sql, values)]

    def run(self, sql, *values):
        self.db.execute(sql, values)

    def script(self, sql):
        self.db.executescript(sql)

    def some(self, sql, count):
        taken = []
        for row in self.db.execute(sql):
            taken.append(dict(row))
            if len(taken) == count:
                break
        return taken

    def together(self, *statements):
        with self.db:
            self.db.execute("BEGIN")
            for sql in statements:
                self.db.execute(sql)
            self.db.execute("COMMIT")

    def one(self, sql):
        return self.db.execute(sql).fetchone()[0]

    def define(self, name, function):
        self.db.create_function(name, 0, function)

    def another(self):
        path = self.path

        class Notes(sqlite3.Connection):
            def __init__(self, *args, **kwargs):
                super().__init__(*args, **kwargs)
                self.execute("INSERT INTO notes (text) VALUES ('opened')")

        db = sqlite3.connect(path, factory=Notes)
        try:
            return [dict(zip(("text", "at"), row)) for row in db.execute("SELECT text, at FROM notes")]
        finally:
            db.rollback()
            db.close()

    def taken(self):
        first = self.db.execute(READ)
        first.fetchone()
        self.db.execute("SELECT 1").fetchall()
        first.fetchone()
        second = self.db.cursor()
        second.execute(READ)
        second.fetchmany(2)
        second.execute(READ)
        second.fetchmany(2)
        second.fetchmany(2)


class Aiosqlite:
    async def open(self, path):
        import aiosqlite

        self.db = await aiosqlite.connect(path, isolation_level=None)
        self.db.row_factory = sqlite3.Row
        await self.db.execute("PRAGMA journal_mode = WAL")

    async def all(self, sql, *values):
        async with self.db.execute(sql, values) as cursor:
            return [dict(row) async for row in cursor]

    async def run(self, sql, *values):
        await self.db.execute(sql, values)

    async def script(self, sql):
        await self.db.executescript(sql)


class Django:
    def __init__(self, path):
        import django
        from django.conf import settings

        # Its connection is asked on the thread that serves, as the others are.
        os.environ["DJANGO_ALLOW_ASYNC_UNSAFE"] = "1"
        settings.configure(DEBUG=True, DATABASES={"default": {"ENGINE": "django.db.backends.sqlite3", "NAME": path}})
        django.setup()
        from django.db import connection

        self.connection = connection

    def _run(self, sql, values):
        cursor = self.connection.cursor()
        cursor.execute(sql.replace("?", "%s") if values else sql, values or None)
        return cursor

    def all(self, sql, *values):
        with self._run(sql, values) as cursor:
            return [dict(zip([c[0] for c in cursor.description], row)) for row in cursor.fetchall()]

    def run(self, sql, *values):
        self._run(sql, values).close()

    def script(self, sql):
        with self.connection.cursor() as cursor:
            cursor.executescript(sql)


class SQLAlchemy:
    def __init__(self, path):
        import sqlalchemy

        self.engine = sqlalchemy.create_engine("sqlite:///" + path)

    def all(self, sql, *values):
        with self.engine.connect() as db:
            return [dict(row._mapping) for row in db.exec_driver_sql(sql, values)]

    def run(self, sql, *values):
        with self.engine.begin() as db:
            db.exec_driver_sql(sql, values)

    def script(self, sql):
        db = self.engine.raw_connection()
        db.executescript(sql)
        db.close()


STORES = {"Python's sqlite3": Sqlite3, "Django": Django, "SQLAlchemy": SQLAlchemy}


async def opened(name, path):
    if name != "aiosqlite":
        return STORES[name](path)
    store = Aiosqlite()
    await store.open(path)
    return store


async def answer(value):
    return await value if inspect.isawaitable(value) else value


async def main():
    store = await opened(os.environ["STORE"], os.environ["DATABASE_URL"])
    await answer(
        store.script("""
  CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, text TEXT NOT NULL, at TEXT DEFAULT CURRENT_TIMESTAMP);
  CREATE TABLE IF NOT EXISTS log (note INTEGER, at INTEGER);
  CREATE TRIGGER IF NOT EXISTS logged AFTER INSERT ON notes BEGIN
    INSERT INTO log VALUES (new.id, unixepoch('now'));
  END;
""")
    )

    async def notes(body):
        await answer(store.run("INSERT INTO notes (text)\n  VALUES (?)", body["text"]))
        return await answer(store.all("SELECT n.text, n.at, l.at AS logged FROM notes n JOIN log l ON l.note = n.id"))

    def times(_):
        return store.all("""SELECT datetime('now') AS now, CURRENT_TIMESTAMP AS stamp, CURRENT_DATE AS day, CURRENT_TIME AS time,
      date('NOW', '+1 day') AS tomorrow, strftime('%s', 'now') AS seconds, typeof(unixepoch()) AS kind,
      unixepoch('now', 'subsec') AS ms, datetime(86400, 'unixepoch') AS given, datetime(NULL) AS none""")

    async def wrong(_):
        try:
            return await answer(store.all("SELECT nope FROM notes"))
        except Exception as e:  # noqa: BLE001
            return str(e)

    async def strict(_):
        await answer(store.script("PRAGMA foreign_keys = ON; DROP TABLE IF EXISTS gone; PRAGMA trusted_schema = OFF"))
        await answer(store.run("INSERT INTO notes (text) VALUES ('strict')"))
        return await answer(store.all("SELECT at FROM notes WHERE text = 'strict'"))

    def together(_):
        store.together("INSERT INTO notes (text) VALUES ('a'), ('b')", "UPDATE notes SET text = 'c'")
        return store.all("SELECT count(*) AS notes FROM notes")

    def nested(_):
        store.define("notes_now", lambda: store.one("SELECT count(*) FROM notes"))
        return store.all("SELECT notes_now() AS notes")

    routes = {
        "/notes": notes,
        "/times": times,
        "/wrong": wrong,
        "/strict": strict,
        "/together": together,
        "/nested": nested,
        "/some": lambda body: [row["value"] for row in store.some(READ, body["count"])],
        "/subsec": lambda _: store.all(
            "SELECT unixepoch('subsec') AS seconds, datetime('SUBSECOND', '+1 day') AS tomorrow, date(' now') AS none"
        ),
        "/large": lambda _: store.all("SELECT date(9223372036854775807) AS none"),
        "/null": lambda _: store.one("SELECT NULL"),
        "/commented": lambda _: store.run("-- why\n/* and * how */ INSERT INTO notes (text) VALUES ('a')"),
        "/another": lambda _: store.another(),
        "/taken": lambda _: store.taken(),
    }

    async def serve(request):
        return web.json_response(await answer(routes[request.path](await request.json())))

    app = web.Application()
    app.router.add_post("/{name}", serve)
    runner = web.AppRunner(app, access_log=None)
    await runner.setup()
    await web.TCPSite(runner, "127.0.0.1", int(os.environ.get("PORT", "0"))).start()
    print("listening %d" % runner.addresses[0][1], flush=True)
    await asyncio.Event().wait()


asyncio.run(main())
