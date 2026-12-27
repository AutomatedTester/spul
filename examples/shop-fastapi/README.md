# The coffee shop, in FastAPI

One of the shops of [`examples/shop`](../shop/README.md), which says what they
all do. This one is the server's half: it answers `/api`, as the
[checkout](../checkout/README.md)'s services do, and serves the pages that
[`shop-react`](../shop-react) builds.

It is laid out as FastAPI's own guide lays out a larger application, and
locked with [uv](https://docs.astral.sh/uv/). [SQLModel](https://sqlmodel.tiangolo.com)
has its tables, in Postgres, [Alembic](https://alembic.sqlalchemy.org) their
migrations, and [Procrastinate](https://procrastinate.readthedocs.io) its
jobs, in the same database. Receipts go out through [Resend](https://resend.com).

## Working on it

```sh
docker compose up -d              # Postgres
cp .env.example .env
uv sync
uv run alembic upgrade heads      # also adds the catalogue, the discount codes and Sam
(cd ../shop-react && npm install && npm run build)
uv run fastapi dev                # http://localhost:8000, and the API's own pages at /api/docs
uv run python -m procrastinate --app app.jobs.jobs worker    # in another terminal: logs the receipts
```

To work on the pages too, run `SHOP_API_URL=http://localhost:8000 npm run dev`
in `shop-react` instead of building them.

```sh
uv run pytest
uv run ruff check
uv run ruff format
uv run mypy
```

The tests make a database of their own beside the shop's, named after it
with `_test`. Without `DATABASE_URL`, the shop and its tests use the server
that `psql` would (`PGHOST`, `PGPORT`, `PGUSER`, `PGPASSWORD`).

## Where things are

- `app/api`: the addresses, a file for each kind of thing.
- `app/schemas.py`: what they read and answer. `app/refusals.py` is how they
  say no.
- `app/carts.py`: changing a cart, and making an order of it, once.
  `app/pricing.py` works out what one comes to, in whole pence.
- `app/jobs.py`: sends an order's receipt, and tries again ten minutes later
  when that fails.
- `app/models.py` and `migrations`: the tables. The job queue brings its own
  migrations, which is why there is more than one head.

## Running it in production

```sh
export UV_NO_DEV=1                # or `uv run` installs the tools for working on it
uv sync --locked
uv run alembic upgrade heads
uv run fastapi run --workers 4
uv run python -m procrastinate --app app.jobs.jobs worker
```

| Variable | |
| --- | --- |
| `DATABASE_URL` | `postgresql://user:password@host:5432/shop` |
| `WEB_DIR` | The built pages: `../shop-react/dist` if not set. |
| `RESEND_API_KEY` | Sends the receipts. Without it they are only logged. |
| `MAIL_FROM` | Who they are from. |

It all works on Windows too, where uvicorn does without uvloop.
