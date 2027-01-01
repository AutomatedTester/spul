"""Orders in MongoDB, of a service whose threads are gevent's."""

from gevent import monkey

monkey.patch_all()

import json  # noqa: E402
import os  # noqa: E402

from gevent.pywsgi import WSGIServer  # noqa: E402
from pymongo import MongoClient  # noqa: E402

orders = MongoClient(os.environ["MONGODB_URI"]).get_default_database().orders


def app(environ, start_response):
    orders.insert_one({"total": 1})
    start_response("200 OK", [("Content-Type", "application/json")])
    return [json.dumps(orders.count_documents({})).encode()]


server = WSGIServer(("127.0.0.1", int(os.environ.get("PORT", "0"))), app, log=None)
server.start()
print("listening %d" % server.server_port, flush=True)
server.serve_forever()
