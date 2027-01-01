# NestJS

Spul runs a NestJS app, with its Postgres database and its workers, and tests it
with no browser. [The table](../frameworks.md) says which versions CI tests, and
where. The app it tests is [an API that takes a shop's
returns](../../probe/conformance/samples/nest/).

## What `spul init` writes

`spul init --config` adds this to `spul.toml` for that API:

```toml
[services.sample-nest]
start = ["node", "dist/main.js"]
runtime = "node"
port = 4001
env = { NODE_ENV = "production" }

[slices.sample-nest]
services = ["sample-nest"]

[world]
slice = "sample-nest"
```

**The server** is your `start:prod` or `start` script, when that is one `node`
command. When neither is, it is `node dist/main.js`, which `nest build` writes.

## What to add

- **Postgres**, 13 or later, installed on your machine. Spul starts a server of its
  own from it. If it does not find it, set `SPUL_POSTGRES_BIN` to its `bin`
  directory.
- **Or MySQL or MariaDB**, as [An app on MySQL or
  MariaDB](../adopting.md#an-app-on-mysql-or-mariadb) says.
- **The database.** `spul init` sees that the API uses Postgres, and not how its tables
  are made. Name the database in the service, and give the command:

  ```toml
  [services.sample-nest]
  database = "returns"

  [databases.returns]
  engine = "postgres"

  [databases.returns.migrate]
  command = ["npm", "run", "migrate"]
  inputs = ["src/migrations", "src/data-source.ts"]
  ```

  Add the `database` line to the service that is there already. Spul finds a
  `migrate` or `db:migrate` script by itself when it is one `node` command, and
  Prisma's and Drizzle's migrations.
- **An answer for each outside service**, as a test reaches no other host:

  ```toml
  [world.fixtures.parcel-label]
  match = { method = "POST", url = "https://api.parcels.example/v1/labels" }
  response = { status = 201, json = { label_url = "https://labels.parcels.example/PX-1.pdf" } }
  ```

- **A worker**, in `workers`, unless `package.json` has a `worker` script that is one
  `node` command.

## Test it

A test sends requests with `session.send`, and Spul answers once the API has settled:
its queries, its calls to others and its jobs are done. `session.history` then says
what it did. [The suite of this API](../../probe/conformance/samples/suite/) runs
unchanged on Express, NestJS and Flask.

## What Spul follows

- **Requests** on Node.js's `http` and `https` servers. `http2` servers are not followed
  yet.
- **Queries** through `pg`, `mysql2` and `mariadb`, and commands to Redis
  through ioredis and node-redis.
  `pg`'s cursors and streams are not followed yet, and queries through another
  driver, such as postgres.js, are not recorded.
- **Jobs** on pg-boss and BullMQ. For another queue, the app
  [says so itself](../../probe/node/README.md).

A service that uses `import` needs Node.js 22.15 or later for its queries and jobs to
be seen.
