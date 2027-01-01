# Django

Spul runs a Django project behind its production server, with its workers and
its Postgres database, and moves their clocks together. [The
table](../frameworks.md) says which versions CI tests, and where. The project it
tests is [a shop](../../examples/shop-django/) on templates and htmx.

## What `spul init` writes

`spul init --config` adds this to `spul.toml` for that shop:

```toml
[services.shop-django]
start = [".venv/bin/python", "-m", "gunicorn", "config.wsgi"]
runtime = "python"
port = 4001
workers = [[".venv/bin/python", "manage.py", "db_worker"]]
database = "shop-django"

[databases.shop-django]
engine = "postgres"

[databases.shop-django.migrate]
command = [".venv/bin/python", "manage.py", "migrate"]
inputs = ["basket/migrations", "catalogue/migrations", "config/settings.py", "customers/migrations", "orders/migrations", "uv.lock"]

[slices.shop-django]
services = ["shop-django"]

[world]
slice = "shop-django"
```

- **The server** is Gunicorn when the project requires it, then Uvicorn, then
  `manage.py runserver`.
- **The worker** runs Django's own tasks, and is there when the project requires
  `django-tasks-db`.

## What to add

- **Postgres**, 13 or later, installed on your machine. Spul starts a server of its
  own from it. If it does not find it, set `SPUL_POSTGRES_BIN` to its `bin`
  directory.
- **Or SQLite**, which needs no server. A new project has its file's path in the
  settings, so all tests would share one file. Have the settings read the path from a
  variable:

  ```python
  DATABASES = {
      "default": {
          "ENGINE": "django.db.backends.sqlite3",
          "NAME": os.environ.get("DATABASE_FILE", BASE_DIR / "db.sqlite3"),
      }
  }
  ```

  Then name that variable in `spul.toml`, and add `database = "shop"` to the service.
  Each test gets a copy of the file that `migrate` makes:

  ```toml
  [databases.shop]
  engine = "sqlite"
  variable = "DATABASE_FILE"
  url = "{path}"

  [databases.shop.migrate]
  command = [".venv/bin/python", "manage.py", "migrate"]
  inputs = ["config/settings.py", "orders/migrations"]
  ```

  If the settings read `DATABASE_URL` already, `spul init` writes this for you.
- **Settings for tests.** With `DEBUG` off, `ALLOWED_HOSTS` has to hold the service's
  name and `localhost`, and the project must not send HTTP to HTTPS. The shop reads
  its settings from variables:

  ```toml
  [services.shop-django.env]
  ALLOWED_HOSTS = "shop-django,localhost"
  DEBUG = "false"
  SHOP_HTTPS = "false"
  SECRET_KEY = "for-tests-alone"
  POSTMARK_SERVER_TOKEN = "for-tests-alone"
  ```

  `migrate` has an `env` of its own, with those that your settings cannot do
  without. Add the line to its table:

  ```toml
  [databases.shop-django.migrate]
  env = { DEBUG = "false", SECRET_KEY = "for-tests-alone", POSTMARK_SERVER_TOKEN = "for-tests-alone" }
  ```
- **Static files.** With `DEBUG` off, run `manage.py collectstatic` before you test.
  Spul does not.
- **An answer for each outside service**, as a test reaches no other host:

  ```toml
  [world.fixtures.postmark]
  match = { method = "POST", url = "https://api.postmarkapp.com/email" }
  response = { json = { ErrorCode = 0, Message = "OK" } }
  ```

## What Spul follows

- **Requests** behind Gunicorn, Uvicorn, Waitress and `runserver`. Daphne, Hypercorn
  and uWSGI are not followed yet.
- **Queries** through psycopg 3 and to SQLite. Those through psycopg 2 are not followed yet.
- **Tasks**: Django's own with `django-tasks-db`, and those of Celery 5.4 or later
  and Procrastinate. Give the command that starts a worker in `workers`. Celery is
  tested with Redis, as a Redis database in `[databases]`.

## Good to know

- Spul builds a Python project from the `[project]` table of its
  `pyproject.toml`, with `uv` when there is a `uv.lock`, and with `pip` otherwise.
  With a `requirements.txt` alone, `spul init` names the project and writes no
  tables.
- `spul test` runs `manage.py test`, or pytest when the project requires it.
- **On Windows** Gunicorn does not run, so the shop starts
  [Uvicorn there](../../examples/shop/stacks/django/serve.py). Celery does not
  support Windows.
