# FastAPI

Spul runs a FastAPI app with its workers and its Postgres database, and moves
their clocks together. [The table](../frameworks.md) says which versions CI
tests, and where. The app it tests is [a shop's
API](../../examples/shop-fastapi/) on SQLModel and Alembic, which also serves
the pages of a React app.

## What `spul init` writes

`spul init --config` adds this to `spul.toml` for that shop:

```toml
[services.shop-fastapi]
start = [".venv/bin/python", "-m", "fastapi", "run"]
runtime = "python"
port = 4001
database = "shop-fastapi"

[databases.shop-fastapi]
engine = "postgres"

[databases.shop-fastapi.migrate]
command = [".venv/bin/python", "-m", "alembic", "upgrade", "heads"]
inputs = ["migrations", "uv.lock"]

[slices.shop-fastapi]
services = ["shop-fastapi"]

[world]
slice = "shop-fastapi"
```

- **The server** is `fastapi run` when the project requires `fastapi[standard]`, and
  Uvicorn otherwise. Spul looks for the app where FastAPI's own command does, such as
  `main.py` and `app/main.py`.
- **The database** is Postgres, and `migrate` is Alembic's `upgrade heads`.

## What to add

- **Postgres**, 13 or later, installed on your machine. Spul starts a server of its
  own from it. If it does not find it, set `SPUL_POSTGRES_BIN` to its `bin`
  directory.
- **Or MongoDB**, 7.0 or later. For a project that requires PyMongo, Motor,
  Beanie or MongoEngine, `spul init` writes `engine = "mongodb"`. The app gets its URL as
  `MONGODB_URI`, or as the name in `variable`. If Spul does not find `mongod`, set
  `SPUL_MONGOD` to it. CI tests PyMongo alone.
- **The worker.** `spul init` says that the shop has Procrastinate jobs, and leaves
  the command to you:

  ```toml
  workers = [[".venv/bin/python", "-m", "procrastinate", "--app", "app.jobs.jobs", "worker"]]
  ```

- **Variables the app needs**, in the service's `env`, with values for tests alone.
- **An answer for each outside service**, as a test reaches no other host:

  ```toml
  [world.fixtures.resend]
  match = { method = "POST", url = "https://api.resend.com/emails" }
  response = { json = { id = "receipt" } }
  ```

- **The pages**, if a separate app has them. See [React with Vite](react.md) for how
  it and the API become one site.

## What Spul follows

- **Requests** behind Uvicorn, with the background tasks that run after a response.
- **Queries** through asyncpg, also under SQLAlchemy and SQLModel, and through
  psycopg 3. Those through psycopg 2 are not followed yet.
- **Commands to MongoDB** through PyMongo 4.13 or later, by both of its clients.
- **Jobs** of Procrastinate, and of Celery 5.4 or later.
- **Time**: `asyncio.sleep`, timeouts and `datetime.now()` are on the test's clock.

## Good to know

- Spul builds a Python project from the `[project]` table of its
  `pyproject.toml`, with `uv` when there is a `uv.lock`, and with `pip` otherwise.
- An API with no page needs no browser. A test sends its requests with
  `session.send`, and Spul answers once the services have settled.
