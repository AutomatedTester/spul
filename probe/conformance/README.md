# The service probe conformance suite

One suite checks every service probe against `spec/probe.md`, "Service
probes". A fake daemon (`src/daemon.ts`) welcomes the probe inside a small
fixture service written in the probe's language (`fixtures/`), the test
drives the service over HTTP, and every message the probe sends must
match `spec/protocol.schema.json`.

`src/probes.ts` lists the probes and how each is loaded, as Spul loads it.
A new probe adds an entry there and a fixture that answers the paths in
`fixtures/README.md`.

The aiohttp, FastAPI and Django services run in the Python probe's environment,
`probe/python/.venv` (see `probe/python/README.md`).

The suite runs on the apps in `samples/` too, which are written with the frameworks
teams use ([samples/README.md](samples/README.md)).

```sh
npm run build -w probe/node -w @spul/sample-express -w @spul/sample-nest
spul build py:spul-probe
npm test -w probe/conformance
```

The checks of the Ruby service, and of the jobs it gives to Sidekiq,
need Ruby 3.3 or later (`SPUL_RUBY` picks which) and `bundle install` in
`probe/ruby`. Without them they are skipped, or fail with
`SPUL_REQUIRE_RUBY=1`. Those of BullMQ and Sidekiq need `redis-server` on the
`PATH` too, or at `SPUL_REDIS_SERVER`: `SPUL_REQUIRE_REDIS=1` fails them
without it. Redis has no build for Windows, so there they are skipped.

`test/mongodb.test.ts` runs a shop on the MongoDB driver and Mongoose
for Node.js, and on both of PyMongo's clients (`fixtures/mongodb`), and needs MongoDB 7.0 or later: `mongod` on the `PATH`,
or at `SPUL_MONGOD`. `SPUL_REQUIRE_MONGODB=1` fails it without one.

`outside: true` in `src/probes.ts` says that a probe sends every client's
requests to other machines to Spul's proxy and refuses the rest.
`test/outside.test.ts` then checks it, with a stand-in for the proxy
(`src/outside.ts`).

`test/celery.test.ts` checks the Python probe with a web server and a worker on
Celery (`fixtures/celery`), in the Python probe's environment. It needs a
Redis server, as the BullMQ checks do, and does not run on Windows, which
Celery does not support.
