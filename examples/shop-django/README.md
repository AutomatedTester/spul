# The coffee shop, in Django

One of the shops of [`examples/shop`](../shop/README.md), which says what they
all do. This one is a Django 6.1 project as `startproject` makes it, locked
with [uv](https://docs.astral.sh/uv/), with Postgres for its data and
[django-tasks-db](https://pypi.org/project/django-tasks-db/) for its jobs.
Receipts go out through [Postmark](https://postmarkapp.com), by way of
[Anymail](https://anymail.dev).

## Working on it

```sh
docker compose up -d          # Postgres
cp .env.example .env
uv sync
uv run manage.py migrate      # also adds the catalogue, the discount codes and Sam
uv run manage.py runserver
uv run manage.py db_worker    # in another terminal: prints the receipts
```

```sh
uv run manage.py test
uv run ruff check
uv run ruff format
```

Without `DATABASE_URL`, the shop and its tests use the server that `psql`
would (`PGHOST`, `PGPORT`, `PGUSER`, `PGPASSWORD`). `uv run manage.py
createsuperuser` lets you in to `/admin/`, where products and discount codes
are changed.

## Where things are

- `catalogue`: the products.
- `basket`: what a browser is about to buy. `pricing.py` works out what that
  comes to, in whole pence.
- `orders`: `checkout.py` turns a basket into an order, once, and `tasks.py`
  sends its receipt, trying again ten minutes later when that fails.
- `customers`: Sam, and Sam's cards.
- `config`: settings and addresses.
- `templates` and `static`: the pages. They work as plain forms and links, and
  where there is JavaScript, [htmx](https://htmx.org) changes the basket in
  place: `basket/views.py` then answers with only a part of its template.

## Running it in production

```sh
export UV_NO_DEV=1            # or `uv run` installs the tools for working on it
uv sync --locked
uv run manage.py collectstatic --noinput
uv run manage.py migrate
uv run gunicorn config.wsgi
uv run manage.py db_worker
```

| Variable | |
| --- | --- |
| `SECRET_KEY` | Signs cookies. Long and random. |
| `DATABASE_URL` | `postgres://user:password@host:5432/shop` |
| `POSTMARK_SERVER_TOKEN` | The Postmark server that sends receipts. |
| `ALLOWED_HOSTS` | The names the shop is reached by, with commas between. |
| `SHOP_HTTPS` | `false` where the shop is reached over plain HTTP. Otherwise it redirects to HTTPS, and its cookies need it. The proxy in front has to set `X-Forwarded-Proto`, over anything a browser sent. |
| `CSRF_TRUSTED_ORIGINS` | Only where a proxy changes the host: the shop's own origin, such as `https://shop.example`. |
| `CONN_MAX_AGE` | How long, in seconds, a database connection is kept for the next request. Not at all if not set; 60 suits gunicorn, but not uvicorn, which would keep too many. |

## On Windows

Everything works but gunicorn, which needs a Unix. Its place is taken by
uvicorn, which `uv sync` installs there instead:

```sh
uv run uvicorn config.asgi:application
```
