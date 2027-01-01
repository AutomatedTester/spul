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

`outside: true` in `src/probes.ts` says that a probe sends every client's
requests to other machines to Spul's proxy and refuses the rest.
`test/outside.test.ts` then checks it, with a stand-in for the proxy
(`src/outside.ts`).

`test/mysql.test.ts` runs a small shop (`fixtures/mysql`) on each driver for
MySQL and MariaDB, with a server of each, which it starts and which will not run
as root. `SPUL_MYSQL_BIN` and `SPUL_MARIADB_BIN` are the directories of their
programs, where those are not on the `PATH`. Python's drivers are in an
environment of their own, which `spul build py:mysql-shop` makes:
`fixtures/mysql/pyproject.toml` says what that takes. Ruby's are a group of
`probe/ruby/Gemfile` that is left out unless asked for: `bundle config set --local
with mysql`, then `bundle install`. What is missing is skipped, or fails with
`SPUL_REQUIRE_MYSQL=1`, `SPUL_REQUIRE_MARIADB=1` and `SPUL_REQUIRE_RUBY_MYSQL=1`.

`test/celery.test.ts` checks the Python probe with a web server and a worker on
Celery (`fixtures/celery`), in the Python probe's environment. It needs a
Redis server, as the BullMQ checks do, and does not run on Windows, which
Celery does not support.
