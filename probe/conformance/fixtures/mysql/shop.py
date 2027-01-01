"""The shop of shop.mjs on one of Python's drivers, which is its argument."""

import json
import os
import signal
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

url = urlsplit(os.environ["DATABASE_URL"])
options = {"host": url.hostname, "port": url.port, "user": url.username, "autocommit": True}
database = url.path[1:]
NOW = "SELECT DATE_FORMAT(NOW(3), '%Y-%m-%d %H:%i:%s.%f') AS now"


class Connection:
    """A connection with a cursor for each statement, whose rows are dicts."""

    def __init__(self, driver, **more):
        self.conn = driver.connect(**{**options, "database": database, **more})
        self.cursors = driver.cursors

    def query(self, sql, values=None):
        with self.conn.cursor(self.cursors.DictCursor) as cursor:
            changed = cursor.execute(sql, values)
            return list(cursor.fetchall()) if cursor.description else changed

    def many(self, sql, values):
        with self.conn.cursor() as cursor:
            return cursor.executemany(sql, values)

    def one_by_one(self, sql):
        with self.conn.cursor(self.cursors.SSCursor) as cursor:
            cursor.execute(sql)
            return [n for (n,) in cursor]

    def call(self, name, values):
        with self.conn.cursor() as cursor:
            cursor.callproc(name, values)
            return cursor.fetchall()[0][0]

    def raw(self, sql):
        self.conn.query(sql)

    def select_db(self, name):
        self.conn.select_db(name)

    def transaction(self):
        self.conn.autocommit(False)
        self.query("INSERT INTO orders (item) VALUES ('kept')")
        self.conn.commit()
        self.query("INSERT INTO orders (item) VALUES ('dropped')")
        self.conn.rollback()
        return self.query("SELECT item FROM orders")

    def anew(self):
        if hasattr(self.conn, "change_user"):
            self.conn.change_user(options["user"], "", database)
        else:
            self.conn.close()
            self.conn.ping(reconnect=True)

    def close(self):
        self.conn.close()


class Async:
    """The same on aiomysql, each connection with a loop of its own thread."""

    def __init__(self, driver, **more):
        import asyncio

        self.driver = driver
        self.loop = asyncio.new_event_loop()
        self.conn = self.run(driver.connect(**{"db": database, **options, **more}))

    def run(self, coroutine):
        async def waited():
            return await coroutine

        return self.loop.run_until_complete(waited())

    def cursor(self, work, *kind):
        async def asked():
            async with self.conn.cursor(*kind) as cursor:
                return await work(cursor)

        return self.run(asked())

    def query(self, sql, values=None):
        async def work(cursor):
            changed = await cursor.execute(sql, values)
            return list(await cursor.fetchall()) if cursor.description else changed

        return self.cursor(work, self.driver.DictCursor)

    def many(self, sql, values):
        return self.cursor(lambda cursor: cursor.executemany(sql, values))

    def one_by_one(self, sql):
        async def work(cursor):
            await cursor.execute(sql)
            return [n for (n,) in await cursor.fetchall()]

        return self.cursor(work, self.driver.SSCursor)

    def call(self, name, values):
        async def work(cursor):
            await cursor.callproc(name, values)
            return (await cursor.fetchall())[0][0]

        return self.cursor(work)

    def raw(self, sql):
        self.run(self.conn.query(sql))

    def select_db(self, name):
        self.run(self.conn.select_db(name))

    def transaction(self):
        self.run(self.conn.autocommit(False))
        self.query("INSERT INTO orders (item) VALUES ('kept')")
        self.run(self.conn.commit())
        self.query("INSERT INTO orders (item) VALUES ('dropped')")
        self.run(self.conn.rollback())
        return self.query("SELECT item FROM orders")

    def anew(self):
        self.conn.close()
        self.run(self.conn.ping(reconnect=True))

    def close(self):
        self.conn.close()
        self.loop.close()


class Django(Connection):
    """The same through Django, which is on mysqlclient."""

    def __init__(self, driver):
        from django.conf import settings
        from django.db import connection

        if not settings.configured:
            shop = {"HOST": url.hostname, "PORT": url.port, "USER": url.username, "NAME": database}
            settings.configure(DATABASES={"default": {"ENGINE": "django.db.backends.mysql", **shop}})
        self.conn = connection

    def query(self, sql, values=None):
        with self.conn.cursor() as cursor:
            cursor.execute(sql, values)
            names = [column[0] for column in cursor.description or ()]
            return [dict(zip(names, row)) for row in cursor.fetchall()] if names else cursor.rowcount

    def transaction(self):
        from django.db import transaction

        # Of this, Django asks the server for its version first.
        assert self.conn.features.supports_transactions and self.conn.mysql_version > (8,)
        with transaction.atomic():
            self.query("INSERT INTO orders (item) VALUES ('kept')")
            try:
                with transaction.atomic():
                    self.query("INSERT INTO orders (item) VALUES ('dropped')")
                    raise KeyError
            except KeyError:
                pass
        return self.query("SELECT item FROM orders")


name = sys.argv[1]
module = "MySQLdb" if name == "django" else name
driver = __import__(module)
Kind = {"django": Django, "aiomysql": Async}.get(name, Connection)
if module != "aiomysql":
    __import__(module + ".cursors")


def open_(**more):
    return Kind(driver, **more)


def on_one(work):
    conn = open_()
    try:
        return work(conn)
    finally:
        conn.close()


def orders(conn, body):
    changed = conn.query("INSERT INTO  orders (item, card)\n  VALUES (%s, %s)", [body["item"], body["card"]])
    rows = conn.query("SELECT item FROM orders WHERE item = %s AND 'a  b' <> \"c  \\\"  d\"", [body["item"]])
    return {"affectedRows": changed, "rows": rows}


def wrong(conn, body):
    try:
        conn.query("SELECT * FROM nowhere")
    except driver.ProgrammingError as error:
        return {1146: "ER_NO_SUCH_TABLE"}[error.args[0]]


def now(conn, body):
    times = [conn.query(NOW)[0]["now"] for _ in range(2)]
    conn.query("INSERT INTO orders (item) VALUES ('clock')")
    return times + [conn.query("SELECT DATE_FORMAT(MAX(at), '%Y-%m-%d %H:%i:%s.%f') AS at FROM orders")[0]["at"]]


def counted(conn, body):
    conn.query("INSERT INTO orders (item) VALUES ('a'), ('b'), ('c')")
    return conn.query("SELECT ROW_COUNT() AS n")[0]["n"]


def later(body):
    threading.Timer(body["ms"] / 1000, on_one, [lambda conn: conn.query("INSERT INTO orders (item) VALUES ('later')")]).start()


def many(body):
    for i in range(body["n"]):
        on_one(lambda conn: conn.query("SELECT %s AS i", [i]))
    return body["n"]


def changes(conn, body):
    conn.query("USE %s" % body["to"])
    conn.query("SELECT 1")
    try:
        conn.query("USE shop_of_no_one")
    except driver.Error:
        pass
    conn.query("SELECT 2")
    if body.get("back"):
        conn.select_db(database)
        conn.query("SELECT 3")


def anew(conn, body):
    conn.query("SELECT 1")
    conn.anew()
    return conn.query(NOW)[0]["now"]


def killed(conn, body):
    id = conn.query("SELECT CONNECTION_ID() AS id")[0]["id"]
    threading.Thread(target=on_one, args=[lambda other: (other.query("SELECT SLEEP(0.2)"), other.query("KILL %d" % id))]).start()
    try:
        conn.query("SELECT SLEEP(20)")
        return "slept"
    except driver.Error:
        return "gone"


def refused(body):
    try:
        open_(port=1)
    except driver.Error as error:
        return "ECONNREFUSED" if error.args[0] in (2002, 2003) else str(error)


def procedure(conn, body):
    conn.query("CREATE PROCEDURE twice (n int) SELECT n * 2")
    return conn.call("twice", [4])


kept = {}


def idle(body):
    """A connection that the server ends while nobody uses it."""
    if body["then"] == "kill":
        kept["conn"] = open_()
        id = kept["conn"].query("SELECT CONNECTION_ID() AS id")[0]["id"]
        return on_one(lambda other: (other.query("KILL %d" % id), other.query("SELECT SLEEP(0.1)"))) and None
    try:
        return kept["conn"].query("SELECT 1")
    except Exception as error:  # noqa: BLE001
        return "%s %s" % (type(error).__name__, error.args[0])


def with_options(body):
    with open(body["file"], "w") as file:
        file.write("[client]\ndatabase=%s\n" % database)
    conn = Kind.__new__(Kind)
    conn.conn = driver.connect(**options, read_default_file=body["file"])
    conn.cursors = driver.cursors
    conn.query("SELECT 1")
    conn.conn.change_user(options["user"], "")
    conn.query("SELECT 2")
    conn.close()


def warned(body):
    kept["conn"] = open_()
    kept["conn"].conn.query(query="DROP TABLE IF EXISTS nothing")
    return kept["conn"].conn.warning_count()


routes = {
    "/idle": idle,
    "/options": with_options,
    "/warned": warned,
    "/warnings": lambda body: len(kept["conn"].conn.show_warnings()),
    "/orders": lambda body: on_one(lambda conn: orders(conn, body)),
    "/none": lambda body: on_one(lambda conn: conn.query("UPDATE orders SET item = 'x' WHERE item = 'nobody'")),
    "/wrong": lambda body: on_one(lambda conn: wrong(conn, body)),
    "/now": lambda body: on_one(lambda conn: now(conn, body)),
    "/counted": lambda body: on_one(lambda conn: counted(conn, body)),
    "/later": later,
    "/ats": lambda body: on_one(lambda conn: conn.query("SELECT item, DATE_FORMAT(at, '%Y-%m-%d %H:%i:%s.%f') AS at FROM orders ORDER BY id")),
    "/many": many,
    "/slow": lambda body: on_one(lambda conn: conn.query("SELECT SLEEP(0.3)")) and None,
    "/database": lambda body: on_one(lambda conn: changes(conn, body)),
    "/anew": lambda body: on_one(lambda conn: anew(conn, body)),
    "/long": lambda body: on_one(lambda conn: conn.query("SELECT LENGTH('%s') AS n" % ("a" * body["length"])))[0]["n"],
    "/killed": lambda body: on_one(lambda conn: killed(conn, body)),
    "/refused": refused,
    "/named": lambda body: on_one(lambda conn: conn.query("SELECT %(n)s AS n", {"n": 5})),
    "/batch": lambda body: on_one(lambda conn: conn.many("INSERT INTO orders (item) VALUES (%s)", [["a"], ["b"]])),
    "/stream": lambda body: on_one(lambda conn: conn.one_by_one("SELECT 1 AS n UNION SELECT 2")),
    "/procedure": lambda body: on_one(lambda conn: procedure(conn, body)),
    "/raw": lambda body: on_one(lambda conn: conn.raw("DELETE FROM  orders")),
    "/transaction": lambda body: on_one(lambda conn: conn.transaction()),
}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        status = 200
        try:
            answer = routes[self.path](body)
        except Exception as error:  # noqa: BLE001
            import traceback

            traceback.print_exc()
            status, answer = 500, {"error": str(error)}
        text = json.dumps(answer).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(text)))
        self.end_headers()
        self.wfile.write(text)

    def log_message(self, *args):
        pass


server = ThreadingHTTPServer(("127.0.0.1", int(os.environ["PORT"])), Handler)
server.daemon_threads = True
signal.signal(signal.SIGTERM, lambda *_: threading.Thread(target=server.shutdown).start())
print("listening %d" % server.server_port, flush=True)
server.serve_forever()
