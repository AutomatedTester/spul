# The conformance fixtures

One small HTTP service per probe language (and per server library where a
probe instruments more than one: `python` serves with `http.server`,
`python-aiohttp` with aiohttp, `python-fastapi` with FastAPI on uvicorn,
`python-django` with Django on waitress, `ruby` with Puma), each answering
the same `GET` paths the same way, so the suite in `test/` checks every probe
with the same steps. A fixture listens on `127.0.0.1` at `PORT` (the suite
passes `0`) and prints `listening <port>` on its own line once it does.

| Path | Answer |
| --- | --- |
| `/hello` | 200 `hello` |
| `/pid` | the id of the process that answers |
| `/status?code=N` | status `N` |
| `/later?ms=N` | 200 `later N`, after a timer of `N` ms on the runtime's clock |
| `/now` | JSON `{"now": <the runtime's wall clock in ms>, "monotonic": <its monotonic clock in ms>}` |
| `/random` | JSON `{"random": <the runtime's random float>}` |
| `/call?url=U` | 200 with the body of `GET U`, made with the runtime's usual HTTP client (`fetch` in Node.js, `urllib.request` in Python, `Net::HTTP.get` in Ruby, `ClientSession` on aiohttp, httpx on FastAPI, `requests` on Django); `via=http` uses the lower-level one (`http.get`, `http.client`, a `Net::HTTP` session) |
| `POST /call` | the same, with `U` as the request's body, read in full before the call |
| `/call?url=U&via=own` | as `via=http`, with an agent of its own that trusts only the certificate in the file `OTHER_CA` |
| `/connect?host=H&port=N` | 200 `connected` once a TCP connection to `H` at `N` is made, or 502 with the error |
| `/declare?id=X` | declares work `X` through the probe's API, 200 |
| `/end?id=X` | ends the work declared as `X`, 200 |
| `/job?id=X&ms=N` | queues job `X` of kind `send-receipt` on queue `jobs` through the probe's API, answers 202 `queued`, then after a timer of `N` ms runs it; with `fail=1` the job fails with `boom`, and with `cancel=1` it is taken off the queue instead of run |
| `/query` | with the database at `DATABASE_URL`, runs `SELECT id, name FROM items WHERE id > $1` with 1, then `UPDATE items SET name = name WHERE id <= $1` with 2, both written over several lines, through the runtime's usual Postgres driver's pool (`pg` in Node.js, `asyncpg` on aiohttp, `psycopg` on FastAPI and Django, `pg` in Ruby), and answers JSON `{"selected": <rows>, "updated": <rows>}` |
| `/sleep?s=N` | runs `SELECT pg_sleep($1)` with `N` the same way, then 200 `slept` |

The `http.server` fixture has no Postgres driver (it uses the standard library
only) and the Ruby one does not use its own yet, so they do not answer
`/query` or `/sleep` and the suite skips the query checks for them.

`outside/` has the certificates of the stand-in for Spul's proxy: `ca.pem`,
what it signed for `api.mail.test`, with its key, and one that signed
nothing. They are for these tests alone. `node/clients.mjs` is another service,
which asks other machines through the clients that Node.js libraries bring.
`python/clients.py` is what the Python fixtures share.

The samples answer the same paths from `conformance/` in each
([../samples/README.md](../samples/README.md)).

A fixture uses the probe's API only where the probe is loaded, and runs
unchanged without it.
