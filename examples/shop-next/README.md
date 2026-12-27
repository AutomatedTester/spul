# The shop, in Next.js

The small coffee shop that [`examples/shop`](../shop/README.md) describes,
written with Next.js's App Router. It is a project of its own, made with
`create-next-app`, and not one of the repository's npm workspaces.

## Running it

It needs Node.js 22.18 or later, pnpm (`corepack enable`) and Postgres.

```sh
pnpm install
cp .env.example .env
docker compose up -d     # or point DATABASE_URL at a Postgres of your own
pnpm db:migrate
pnpm dev                 # http://localhost:3000
pnpm worker              # beside it: sends the receipts
```

In production it is `pnpm build`, `pnpm db:migrate`, then `pnpm start` and
`pnpm worker` side by side, with `RESEND_API_KEY` set and `MAIL_TO` not. The
build needs no database. Its cookies are for HTTPS only,
unless `SITE_URL` says that people reach the shop over plain HTTP.

## How it is put together

| Where                       | What                                                                          |
| --------------------------- | ----------------------------------------------------------------------------- |
| `src/app`                   | The pages, each with its server actions beside it                             |
| `src/components`            | What more than one page draws                                                 |
| `src/data`                  | All the pages know of the database. It runs on the server only                |
| `src/db`, `drizzle`         | The tables (Drizzle ORM), and their migrations, which also fill the catalogue |
| `src/jobs`, `src/worker.ts` | Receipts, on a pg-boss queue in the same database                             |
| `src/emails`                | The receipt, in React Email, sent with Resend                                 |
| `src/lib`                   | Prices, cards, dates and forms: plain functions                               |

- **Pages** are server components. Each sends its heading at once and streams
  the rest. The catalogue is cached, and refreshed hourly; baskets and orders never are.
- **Forms** are server actions checked with Zod.
- **Paying** is one transaction: the order, the end of the basket and the
  receipt's job commit together or not at all. It holds the basket's row, so
  paying twice gives back the first order. The form sends the total it
  showed, and a basket whose total has changed since is not charged.
- **A receipt** that Resend refuses is tried again after ten minutes, five
  times. It carries an idempotency key, so a job that runs twice sends one.

## Tests

```sh
pnpm test        # Vitest
pnpm typecheck
pnpm lint
```

The tests need no database or browser. Those of the server run on PGlite, a
Postgres inside the test's process, with the shop's own migrations and queue;
those of the forms run in jsdom. PGlite has one connection, so what happens
when two tabs pay at the same moment is not tested here. The end-to-end suite is the one every shop
shares, in `examples/shop`.

After a change to `src/db/schema.ts`, `pnpm db:generate` writes its migration.
