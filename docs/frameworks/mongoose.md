# Express on MongoDB

Spul runs an Express app with its MongoDB database, through Mongoose or the driver
alone, and tests it with no browser. [The table](../frameworks.md) says which
versions CI tests, and where. The app it tests is [an API that takes a shop's
returns](../../probe/conformance/samples/mongoose/). What is the same with any
database is in [the guide for Express](express.md).

## What `spul init` writes

`spul init --config` adds this to `spul.toml` for that API:

```toml
[services.sample-mongoose]
start = ["node", "dist/server.js"]
runtime = "node"
port = 4001
env = { NODE_ENV = "production" }
database = "sample-mongoose"

[databases.sample-mongoose]
engine = "mongodb"

[slices.sample-mongoose]
services = ["sample-mongoose"]

[world]
slice = "sample-mongoose"
```

**The variable** that the app reads its URL from is `MONGODB_URI`, unless your
`.env.example` or your Prisma schema has another one for it. Then `spul init` adds it
as `variable`.

## What to add

- **MongoDB**, 7.0 or later, installed on your machine. Spul starts a server of its
  own from it for each session, as a replica set, so transactions and change streams
  work. If `mongod` is not on your `PATH`, set `SPUL_MONGOD` to it.
- **The command that makes your indexes**, or the first documents. The database starts
  empty without one. Spul keeps what the command wrote, and gives each test a copy:

  ```toml
  [databases.sample-mongoose.migrate]
  command = ["npm", "run", "migrate"]
  inputs = ["src/migrate.ts", "src/returns/model.ts"]
  ```

  `inputs` are the files that decide what it writes. Spul finds a `migrate` or
  `db:migrate` script by itself when it is one `node` command on a file that is there.
  An app that lets Mongoose make its indexes as it starts needs none of this.
- **In CI**, [a step that downloads MongoDB](../ci.md#mongodb).

## Test it

A test sends requests with `session.send`, and Spul answers once the API has settled.
`client: "none"` says that it needs no browser:

```ts
import assert from "node:assert/strict";
import { test } from "@spul/test";

test("an order's returns are found by the order", { client: "none" }, async (session) => {
  await session.send("sample-mongoose", { method: "GET", path: "/returns?order=1001" });
  const { events } = await session.timeline({ streams: ["service"] });
  const statements = events.map((event) => (event.body as { statement?: string }).statement);
  assert.ok(statements.includes("find returns {order}"));
});
```

The timeline has each command as a statement: the collection and the fields of the
filter, and never a value. [The suite of this API](../../probe/conformance/samples/suite/) is the one
that runs on Postgres too.

## What Spul follows

- **Commands** through the `mongodb` driver, 4 to 8, and so through Mongoose, 6 to 9.
  Each is work until it is answered. A change stream that waits is not.
- **Time.** An `ObjectId` and `new Date()` come from the test's clock. Documents that
  expire by an index do so once that clock gets there, so a test can move a day on and
  find a session gone. [The limits](../limits.md#your-services) say what stays on real
  time.
