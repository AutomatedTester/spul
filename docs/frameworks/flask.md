# Flask

Spul runs a Flask app with its Postgres database, and tests it with no browser.
[The table](../frameworks.md) says which versions CI tests, and where. The app
it tests is [an API that takes a shop's
returns](../../probe/conformance/samples/flask/), on Flask-SQLAlchemy and
Waitress.

## What `spul init` writes

Nothing: a Flask project does not say how it is started. `spul init` finds the app
and tells you so, and you write the tables.

## What to add

This is all that API needs:

```toml
[services.returns]
start = [".venv/bin/python", "-m", "waitress", "--listen=127.0.0.1:4001", "--call", "returns_api:create_app"]
runtime = "python"
port = 4001
database = "returns"
ready = "/healthz"

[databases.returns]
engine = "postgres"

[databases.returns.migrate]
command = [".venv/bin/python", "-m", "flask", "--app", "returns_api", "db", "upgrade"]
inputs = ["migrations"]

[slices.returns]
services = ["returns"]

[world]
slice = "returns"

[world.fixtures.parcel-label]
match = { method = "POST", url = "https://api.parcels.example/v1/labels" }
response = { status = 201, json = { label_url = "https://labels.parcels.example/PX-1.pdf" } }
```

- **`start`** is your production server, on the service's port. Leave out `ready` if
  the app has no such path.
- **`migrate`** is Flask-Migrate's own command.
- **Postgres**, 13 or later, installed on your machine. Spul starts a server of its
  own from it. If it does not find it, set `SPUL_POSTGRES_BIN` to its `bin`
  directory.
- **Or MySQL or MariaDB**, as [An app on MySQL or
  MariaDB](../adopting.md#an-app-on-mysql-or-mariadb) says.
- **The fixture** answers for another company's API, as a test reaches no other host.

## Test it

A test sends requests with `session.send`, and Spul answers once the API has settled:
its queries, its calls to others and its jobs are done. `session.history` then says
what it did. [The suite of this API](../../probe/conformance/samples/suite/) runs
unchanged on Express, NestJS and Flask.

## What Spul follows

- **Requests** behind Waitress, Gunicorn and Uvicorn. uWSGI is not followed yet.
- **Queries** through psycopg 3, `mysqlclient` and PyMySQL, also under SQLAlchemy.
  Those through psycopg 2 are not followed yet.
- **Jobs** of Celery 5.4 or later and of Procrastinate. For another queue, the app
  [says so itself](../../probe/python/README.md).

## Good to know

Spul builds a Python project from the `[project]` table of its `pyproject.toml`,
with `uv` when there is a `uv.lock`, and with `pip` otherwise.
