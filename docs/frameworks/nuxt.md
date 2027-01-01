# Nuxt

Spul runs a Nuxt app on the server it builds, with its database, and knows when
a page is hydrated. [The table](../frameworks.md) says which versions CI tests,
and where. The app it tests is [a shop](../../examples/shop-nuxt/) on Nuxt UI
and Drizzle.

## What `spul init` writes

`spul init --config` adds this to `spul.toml` for that shop:

```toml
[services.shop-nuxt]
start = ["node", ".output/server/index.mjs"]
runtime = "node"
port = 4001
env = { NODE_ENV = "production" }
database = "shop-nuxt"

[databases.shop-nuxt]
engine = "postgres"

[databases.shop-nuxt.migrate]
command = ["node", "node_modules/drizzle-kit/bin.cjs", "migrate"]
inputs = ["drizzle.config.ts", "pnpm-lock.yaml", "server/database/migrations"]

[slices.shop-nuxt]
services = ["shop-nuxt"]

[world]
slice = "shop-nuxt"
```

- **The server** is what `nuxt build` writes. If your build script is
  `nuxt generate`, there is none, and Spul serves `.output/public`.
- **The database** is Postgres, and `migrate` is Drizzle's own command. A
  `db:migrate` script that is one `node` command comes first, and Prisma's
  migrations work too.

## What to add

- **Postgres**, 13 or later, installed on your machine. Spul starts a server of its
  own from it. If it does not find it, set `SPUL_POSTGRES_BIN` to its `bin`
  directory.
- **Or MySQL or MariaDB**, as [An app on MySQL or
  MariaDB](../adopting.md#an-app-on-mysql-or-mariadb) says.
- **Variables the app needs**, in the service's `env`. The built server does not
  read `.env`. Those of `runtimeConfig` start with `NUXT_`:

  ```toml
  env = { NODE_ENV = "production", NUXT_MAIL_URL = "https://mail.example.com/send" }
  ```

- **An answer for each outside service**, as a test reaches no other host:

  ```toml
  [world.fixtures.mail]
  match = { method = "POST", url = "https://mail.example.com/send" }
  response = { status = 202 }
  ```

- **A path that says the server is ready**, if you have one, as
  `ready = "/healthz"`. Otherwise it is ready once its port answers.

## What Spul follows

- **Hydration.** The first tap waits until Vue has taken the page over, also when
  its scripts are slow.
- **Queries** through `pg`, `mysql2` and `mariadb`. Those through another driver,
  such as postgres.js, are not recorded.
- **Jobs** on pg-boss, also when Nitro bundles it. The shop's server works its own
  queue, so it needs no `workers`. Spul does not see BullMQ or a Redis client in
  a bundle.
