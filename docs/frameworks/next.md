# Next.js

Spul runs a Next.js app on its production build, with its database and its
workers, and knows when a page is hydrated. [The table](../frameworks.md) says
which versions CI tests, and where. The app it tests is [a
shop](../../examples/shop-next/) on the App Router, with a second one on the
[Pages Router](../../examples/shop/stacks/next/pages-router/).

## What `spul init` writes

`spul init --config` adds this to `spul.toml` for that shop:

```toml
[services.shop-next]
start = ["node", "node_modules/next/dist/bin/next", "start"]
runtime = "node"
port = 4001
env = { NODE_ENV = "production" }
workers = [["node", "--import", "tsx", "src/worker.ts"]]
database = "shop-next"

[databases.shop-next]
engine = "postgres"

[databases.shop-next.migrate]
command = ["node", "--import", "tsx", "src/db/migrate.ts"]
inputs = ["drizzle", "pnpm-lock.yaml", "src/db"]

[slices.shop-next]
services = ["shop-next"]

[world]
slice = "shop-next"
```

- **The server** is your own `start` script when that is one `node` command, and
  otherwise `next start`. With `output: "standalone"`, it is the server the build
  makes, which has no static files until your build copies `public` and
  `.next/static` beside it.
- **The worker** is there because `package.json` has a `worker` script that is one
  `node` command.
- **The database** is Postgres, and `migrate` is your `db:migrate` script. Without
  one, Spul looks for Prisma's or Drizzle's migrations.
- **With `output: "export"`** there is no server. Spul serves the `out` directory.

## What to add

- **Postgres**, 13 or later, installed on your machine. Spul starts a server of its
  own from it. If it does not find it, set `SPUL_POSTGRES_BIN` to its `bin`
  directory.
- **Or MySQL or MariaDB**, as [An app on MySQL or
  MariaDB](../adopting.md#an-app-on-mysql-or-mariadb) says.
- **Variables the app needs.** `spul init` lists the names in `.env.example`. Give
  each one the app cannot start without a value for tests alone, in the service's
  `env`:

  ```toml
  env = { NODE_ENV = "production", RESEND_API_KEY = "re_test" }
  ```

  What the build reads, such as a `NEXT_PUBLIC_` variable, is written into its
  files. Set that when you run `spul build`.
- **An answer for each outside service.** A test reaches no other host, so say
  what the mail provider answers:

  ```toml
  [world.fixtures.mail]
  match = { method = "POST", url = "https://api.resend.com/emails" }
  response = { status = 200, json = { id = "receipt" } }
  ```

- **Every file the migrations read**, in `inputs`. Spul makes the database again
  only when one of them changes.

## What Spul follows

- **Hydration.** The first tap on a page waits until React has taken it over, on
  both routers. You add nothing to the app.
- **Queries** through `pg`, which Drizzle uses here, `mysql2` and `mariadb`. Those
  through another driver, such as postgres.js, are not recorded.
- **Jobs** on pg-boss, also when the build bundles it. With BullMQ, or a Redis
  client, keep the package out of the bundle, with Next.js's
  `serverExternalPackages`: Spul does not see one that is bundled.

## Good to know

- After a tap that changes the page, Next.js tells screen readers the new page's
  title, or its heading if React has no title yet. Which one it is can differ
  between two runs on the same code. No test of the shop fails for it.
- `spul test` runs the `test` script in `package.json`, so Vitest and Jest work
  as they are.
