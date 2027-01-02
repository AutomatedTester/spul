# The services contract

A client rarely works alone: behind it are services, a database and queues,
written in whatever languages their teams chose. This file fixes how
`spul.toml` declares them, what Spul gives each service when it starts
one, and how every process's events join one causal timeline. The shapes
are in [`services.schema.json`](services.schema.json) (the tables),
[`timeline.schema.json`](timeline.schema.json) (`Origin`, `ServiceBody`) and
[`protocol.schema.json`](protocol.schema.json) (the service probe's
messages); the names below are their `$defs`. How a service probe talks to
the daemon is in [`probe.md`](probe.md).

## The tables

`spul.toml` declares services in `[services]`, named sets of them in
`[slices]` and the databases they use in `[databases]`
(`ServicesConfig`). All three are optional, and nothing changes for a
repository without them.

```toml
[services.cart]
start = ["node", "src/server.js"]
dir = "examples/checkout/cart"
runtime = "node"
port = 4001
database = "checkout"
periodic = [{ name = "order-email-retry", every_ms = 600000 }]

[services.pricing]
start = ["python", "-m", "pricing"]
dir = "examples/checkout/pricing"
runtime = "python"
port = 4002
ready = "/healthz"

[slices.checkout]
services = ["cart", "pricing"]

[databases.checkout]
engine = "postgres"
migrations = "examples/checkout/db/migrations"
```

A service (`Service`) says how to start it (`start`, a program and its
arguments run without a shell in `dir`), what it runs on (`runtime`), the
port it listens on if that is fixed, the database it uses, its declared
periodic work, whether it carries a probe and the workers that run beside it.

| Field | Default | Means |
| --- | --- | --- |
| `start` | required | The program and its arguments. |
| `dir` | the directory of `spul.toml` | Where `start` runs. |
| `runtime` | required | `node`, `python`, `ruby` or `other`: which probe Spul loads. |
| `workers` | none | Processes of the service that run beside `start`, such as a job runner (below). |
| `port` | a free one in each session | The one port it can listen on ([below](#the-port-a-service-listens-on)). |
| `ready` | none | A path Spul polls with `GET` until it answers 2xx; without it, the service is ready once its port accepts connections. |
| `env` | none | Extra environment variables. A value can hold the address of a service or a database ([below](#the-names-an-app-has-for-an-address)). |
| `database` | none | A key of `[databases]`, or a list of them; Spul sets the variable of each, `DATABASE_URL`, `REDIS_URL` or `MONGODB_URI`, by its engine, unless it says otherwise. |
| `probe` | `true` for `node`, `python` and `ruby`, `false` for `other` | Whether Spul loads its service probe. |
| `periodic` | none | Work on a schedule, which settling never waits for. |

A probe is loaded with no change to the application (see
[`probe.md`](probe.md) for how): Node.js through `--import` in
`NODE_OPTIONS`, Python through a `sitecustomize` module on `PYTHONPATH`, Ruby
through `-r` in `RUBYOPT`. A
probe's `hello` does not make a service ready, since the probe loads
before the application binds its port: a service is ready when `ready`
answers 2xx, or, without `ready`, when its port accepts connections. A
service with `probe = false`, or whose runtime has no probe, still runs:
its traffic passes through the world as every service's does (tapes, the
hold, faults and trace ids), it is settled on that traffic (no response is
due from it), and every run that starts it declares
`service:<name> has no probe` as nondeterminism instead of failing.
`runtime = "other"` with `probe = true` is rejected. A slice or a
service that names a service or database not declared is a tool error.

A slice (`Slice`) names the services that run for real in a test. A call to
a service outside the slice is answered by the world from fixtures and
tapes, exactly as a client's request is, so a test can run against one
service with its neighbours taped. Which slice a test runs against is part
of its world.

### The port a service listens on

Each session gives a service a free port, so that sessions can run at the
same time. An app takes it from wherever it takes its port now:

| The app has its port from | The table says |
| --- | --- |
| `PORT` | nothing |
| another variable | `env = { APP_PORT = "${port}" }` |
| its command | `start = [".venv/bin/python", "-m", "uvicorn", "shop:app", "--port", "${port}"]` |
| its own code or configuration | `port = 3000`, the same one |

`${port}` is the service's port in the arguments of `start` and of each of
`workers`, and in the values of `env`, as often as it is there. Any other
`${...}` in an argument reaches the program as it is written.

With `port`, sessions that run the service take turns: one that starts while
another has the port waits until that one has ended. A session of the same
test would wait for itself, so it is a tool error, as is a second session of
no test. So is one that would have to wait while another session of its test
has a port, and a port that a program of no session has. Other services of the slice can have free ports.

A test never needs the port. The page and `http.send` reach a service by its
name, `http://<service>/`, in every session, and that is the address its
cookies and storage are kept under. A service with no `port` hears that name
as the `Host` of each request that comes through the world, whoever sent it;
one with a `port` hears `localhost:<port>` from other services and `http.send`.

What a session's addresses are is no part of what a test did. So where a run
or a tape would have `localhost`, `127.0.0.1` or `[::1]` with a port that the
session chose, it has the service's name in their place: a page with a link to
`http://localhost:23041/reset` is recorded with `http://shop/reset`, and a test
reads that in the answer to `http.send`, as in `request.list`. What the app and
its page receive is never changed, and a port with no host before it stays.

### Workers

Many applications run their background jobs in a process of their own, as a
`Procfile` with a `web` and a `worker` line does. `workers` lists those
processes, each a program and its arguments:

```toml
[services.shop]
start = ["bin/rails", "server"]
runtime = "ruby"
port = 3000
database = "shop"
workers = [["bin/jobs"]]
```

A worker belongs to its service: it runs in the service's `dir` with the
service's variables, except `PORT`, since it listens on nothing. Workers
start once every service of the slice is ready, so one may ask any of them as
soon as it runs; no service may need a worker to become ready. Each has a `SPUL_PROBE_TOKEN` of its own, by
which the daemon knows which worker a probe is in, and a session starts once
a probe has connected with each, or, without a probe, once each runs. That
probe may be a launcher's, such as `npm`'s, with the worker itself still to
come: a job queued before then waits, and settling waits with it. A worker
that exits before the session is ready is a tool error that shows the end of
its output, and one that exits while a test runs fails the test, as it does
for `start`. How settling
follows a job from the process that queues it to the one that runs it is in
[`probe.md`](probe.md).

### Databases

A database (`Database`) is a Postgres, a MySQL or MariaDB
([below](#mysql-and-mariadb)), a SQLite ([below](#sqlite)), a Redis
([below](#redis)) or a MongoDB one ([below](#mongodb)). A Postgres, a MySQL or a MariaDB database is built in one
of two ways.
`migrations` is a directory whose files Spul applies in name order. `migrate`
(`Migrate`) is the project's own command, for a framework that keeps its
migrations in a form only it can read:

```toml
[databases.shop]
engine = "postgres"

[databases.shop.migrate]
command = ["bin/rails", "db:prepare"]
dir = "examples/shop-rails"
env = { RAILS_ENV = "production" }
inputs = ["examples/shop-rails/db"]
```

The command runs without a shell in `dir`, with `env`
(which can take [parts of the URL](#the-names-an-app-has-for-an-address)) and with
`DATABASE_URL`, or the database's `variable`, naming an empty database. It runs before any service starts,
with no probe and on real time. If it exits with anything but 0, the session
fails to start with a tool error that shows the end of its output. `inputs`
names the files and directories that decide what it writes; Spul cannot see
what else a command reads, so a file missing from `inputs` leaves an old
database in use.

Some frameworks keep a cache or a queue in databases of their own, as a new
Rails app does in production. `also` names those, each by the variable that
carries its URL:

```toml
[databases.shop]
engine = "postgres"
also = { CACHE_DATABASE_URL = "cache", QUEUE_DATABASE_URL = "queue" }
```

They are part of `shop`, on the same server: they start empty, one `migrate`
command builds them all, and they are copied, reset and snapshotted together.
The command, and every service that names `shop`, gets each URL. Their names
on the server are `shop_cache` and `shop_queue`.

Spul runs one Postgres server for a slice
and gives each service that names the database its URL.

Each session has a server of its own, with the databases as they were
built. A daemon may build them once and give each session a copy, until a
migration changes, or, for `migrate`, until its command, `dir`, `env`, an
input or the form of its URL does. It does not when a file in `migrations` reads another file or
server, or writes the time. A row that a migration or a command inserts may
still take its time or random id from the real clock, and then has the same
value in every session given that copy.

#### The database's clock

An app also reads the time in SQL: a column that defaults to `now()`, or a
job queue that takes the jobs due by `now()`. In a session whose clock is
virtual, `now()`, `transaction_timestamp()`, `statement_timestamp()` and
`clock_timestamp()` give the session's time in every database Spul made,
with no change to the app or its libraries:

- On its own server, Spul replaces those four functions in the templates that
  databases are made from, `template0` too. This needs Postgres 13 or later.
  The new ones have the same names, in `pg_catalog`, and read a table there
  with one row, `pg_catalog.spul_clock`, which every role may read, and which
  is unlogged, so that a publication of all tables does not stop Spul setting
  the time. While it is empty they give the real time, by calling Postgres's
  own functions, which keep other names. A migration, a dump (the table's
  grant is recorded as one Postgres came with) and a framework that lists an
  app's tables see nothing new.
- The table is empty while databases are built, and in a session with no
  virtual clock.
- The time is set before a session's services start, after a reset, and at
  each stop of the clock on its way to a new time, before any timer due then
  fires. A timer never finds the database behind it.
- The default of a column or of a domain that is `CURRENT_TIMESTAMP` or
  another of SQL's keywords for the time, which are no functions, is rewritten
  to a function's call once the databases are built.

These still read the real clock: the keywords in a query, in a function's
body, in the default of a function's parameter, or in the default of a table
made after the services started; the constants `'now'` and `'today'`; and
`age()` of one time. Postgres itself always runs on real time, so its
timeouts, locks and vacuum work as ever. A database that Spul did not make is
left alone.

The time a queue reads is only half of what it needs. A worker that looks for
jobs over and over goes on doing so on real time, and the probe says which
job is queued and which runs ([`probe.md`](probe.md)).

#### Redis

A Redis database holds a queue, a cache or the like, and starts empty:

```toml
[services.shop]
start = ["node", "dist/server.js"]
runtime = "node"
port = 3000
database = ["shop", "jobs", "cache"]

[databases.jobs]
engine = "redis"

[databases.cache]
engine = "redis"
variable = "CACHE_URL"
```

- It has no `migrations`, `migrate`, `also` or `seed`.
- A service gets its URL as `REDIS_URL`, or in `variable`, which a Postgres
  database can have too, and which its `migrate` command then gets instead
  of `DATABASE_URL`.
- Each variable comes from one place. If two databases of a service, one of
  their `also` tables, or the `env` of the service or of `migrate` set the
  same one, that is a tool error that names both and says to give a database
  another `variable`. A service that names no Redis database can set
  `REDIS_URL` in its `env`. It never gets the `REDIS_URL` of the machine
  Spul runs on, which may be a real server's.
- Each Redis database of a session is a server of its own with no
  persistence of its own. A reset empties it, functions and scripts too.
- A snapshot holds each key's value and the time it had left, so a session
  can start from it at any time later, and gives the key that time again
  ("Snapshots of a slice" in [`world.md`](world.md)). A reset closes the
  services' connections, as for Postgres, and the URL does not change.
- What the probe records of it, and what it waits for, is in
  [`probe.md`](probe.md), "Redis".
- **Expiry keeps real time.** Redis ends a key's time to live by the
  machine's clock, so `clock.advance` expires nothing. A queue library that
  renews its lock on a job with a timer would lose it while the session's
  clock stands still, so the probe renews it for a library it knows, as it
  does for BullMQ. With another, a job that runs for longer in real time than
  its lock can lose it.
- Spul runs the `redis-server` on `PATH`, or the one that
  `SPUL_REDIS_SERVER` names. If there is none, the session fails to start
  with a tool error that says so. Redis has no build of its own for Windows;
  a compatible server works there.

#### MongoDB

A MongoDB database starts empty, or as the project's own command leaves it:

```toml
[databases.shop]
engine = "mongodb"

[databases.shop.migrate]
command = ["npm", "run", "seed"]
inputs = ["scripts/seed.js"]
```

- `migrate` is optional, and works as for Postgres: the command gets the URL,
  what it writes is kept until the command or an input changes, and each
  session has a copy. It has no `migrations`, `also` or `seed`.
- A service gets its URL as `MONGODB_URI`, or in `variable`. The URL names a
  database called as its key in `[databases]` is, such as
  `mongodb://127.0.0.1:27017/shop`. The server is the session's alone, so an
  app that names other databases on it itself can use them, and `migrate`
  can fill them. The key cannot be `admin`, `config` or `local`, which are
  MongoDB's own. The rules about variables are those for Redis, so a service
  never gets the `MONGODB_URI` of the machine Spul runs on.
- Each MongoDB database of a session is a server of its own, a replica set of
  one, so transactions and change streams work.
- A snapshot holds every database on the server. A reset closes the services'
  connections, as for Postgres, and the URL does not change.
- What the probe records of it, and what it waits for, is in
  [`probe.md`](probe.md), "MongoDB".
- **Documents expire by the session's clock.** MongoDB deletes the documents
  that a TTL index says are over by the machine's clock, which may be years
  from the session's. That is turned off while `migrate` runs and in a session
  whose clock is virtual. There Spul deletes them itself: before the services
  start, after a reset or a restore, and at each stop of the clock on its way
  to a new time, before any timer due then fires. What an open
  transaction holds goes at the first stop after it. The documents of a
  time-series collection do not expire in such a session, nor do those of a
  clustered one that expire without an index.
- **The server's own time stays real.** `$$NOW`, `$currentDate` and
  `$$CLUSTER_TIME` give the machine's. An id or a date that the app's driver
  makes has the session's.
- Spul runs the `mongod` on `PATH`, or the one that `SPUL_MONGOD` names, of
  version 7.0 or later. If there is none, the session fails to start with a
  tool error that says so.

#### MySQL and MariaDB

`engine = "mysql"` and `engine = "mariadb"` are two engines, as the two servers
differ, and each runs only its own. All that is said of a Postgres database
above, but for its clock, goes for one of these: `migrations` or `migrate`
builds it, `also` names others beside it, and each session has a server of its
own on a copy.

```toml
[databases.shop]
engine = "mysql"
url = "mysql+pymysql://{user}@{host}:{port}/{database}"

[databases.shop.migrate]
command = ["alembic", "upgrade", "head"]
inputs = ["migrations"]
```

- A service gets its URL as `DATABASE_URL`, or in `variable`, such as
  `mysql://spul@127.0.0.1:3306/shop`. The user has no password and
  every right on the server, which is the session's alone. `url`
  gives another form of it, and of those of `also`, for a library that reads
  its driver from the URL, as SQLAlchemy does, or its settings. In it, `{host}`,
  `{port}`, `{user}` and `{database}` stand for those, and it needs `{port}`
  and `{database}`.
- The files in `migrations` are run by the server's own client, so
  `DELIMITER` works. No transaction is put around them: a statement that
  changes a table ends one.
- The names of the server's own databases (`mysql`, `sys`,
  `information_schema` and `performance_schema`) cannot be a database's, nor
  what one of `also` comes to. No two databases that are built, of whichever
  engine, have the same name, as that is all a query's record says of its
  database.
- **The time in SQL is the session's, for a service with a probe.** Both
  servers let a connection set the time that its statements read, so the
  service's probe does that ([`probe.md`](probe.md), "MySQL and MariaDB"), and
  `NOW()`, `CURRENT_TIMESTAMP`, `SYSDATE()` and the like give the session's
  time wherever they stand: in a query, a column's default, `ON UPDATE`, a
  trigger or a function. Spul starts the server with `sysdate_is_now`, without
  which `SYSDATE()` would not. The server's time zone is UTC, on every machine.
  While databases are built, and for a service with no
  probe or a driver that the probe does not know, they give the real time.
- Events (`CREATE EVENT`) do not run, as the server would run them by the
  machine's clock.
- Spul runs the `mysqld` or `mariadbd` on `PATH`, or the one in the directory
  that `SPUL_MYSQL_BIN` or `SPUL_MARIADB_BIN` names: MySQL 8.0 or later, or
  MariaDB 10.11 or later. If there is none, the session fails to start with a
  tool error that says so. Neither server runs as root.

#### SQLite

A SQLite database is a file, and no server runs for it:

```toml
[databases.shop]
engine = "sqlite"
url = "file:{path}"

[databases.shop.migrate]
command = ["npx", "prisma", "migrate", "deploy"]
inputs = ["prisma"]
```

- **The file.** Each session has a directory of its own with a copy of the
  file as it was built, `shop.sqlite3` here, and those of `also` beside it, as
  `shop_cache.sqlite3`. The directory goes when the session ends. A service
  that opens a file of its own choice, and not the one it is given, keeps what
  it wrote there from one test to the next.
- **The variable.** It is `DATABASE_URL`, or `variable`. It holds
  `sqlite:///{path}`, where `{path}` is the file's absolute path, with `/`
  between its parts on Windows too: `sqlite:////tmp/a/shop.sqlite3`, which
  SQLAlchemy, Rails and the usual Django settings read. `url` gives another
  form, for the variables of `also` too: `file:{path}` for Prisma and libSQL,
  `{path}` for an app that opens a file by its path. The path is written as it
  is, with nothing escaped. The rules about variables are those for Redis.
- **How it is built.** By `migrations` or `migrate`, as for Postgres, or by
  neither: then there is no file until the service makes it. `migrate` gets
  the variable too, and the file it names is not there yet. A command that
  leaves no file there is a tool error, since it wrote to another. Spul applies
  the files of `migrations` with the SQLite it carries, each in one
  transaction unless the file begins one itself. There is no `seed`.
- **Its log.** What a command left in a write-ahead log (`-wal`) is in the
  file before it is copied. The file keeps its journal mode.
- **A snapshot** holds a copy of each file, and a session that starts from it
  gets a copy of that. A reset puts a file back through SQLite, so the
  services' connections stay open and the variable does not change.
- What the probe records of it is in [`probe.md`](probe.md), "SQLite".

**Its clock is the session's.** SQLite runs inside the service, so the probe
gives it the time, in each connection that a library it knows opens. In a
session whose clock is virtual, `date()`, `time()`, `datetime()`,
`julianday()`, `unixepoch()`, `strftime()` and `timediff()` of `'now'`, and
`CURRENT_TIMESTAMP`, `CURRENT_DATE` and `CURRENT_TIME`, give the session's time
wherever they are: in a query, a column's default, a trigger or a view. While
a database is built they give the machine's.

### What Spul sets in a service

Spul starts each service in the slice with its `env` and these variables,
which `env` cannot set. The schema rejects them there, except `REDIS_URL`,
`MONGODB_URI` and a name that a database's `variable` gives, which are a tool error when a
database of the service sets them too:

| Variable | Value |
| --- | --- |
| `PORT` | The port it is to listen on ([above](#the-port-a-service-listens-on)). |
| `DATABASE_URL`, `REDIS_URL`, `MONGODB_URI` | The URL of each database it names, or the form its `url` gives, in that database's `variable` where it has one, and each variable of its `also`. |
| `SPUL_SERVICE_<NAME>_URL` | For each other service, the URL that reaches it through the world. `<NAME>` is the service's name upper-cased, with `-` read as `_`. |
| `SPUL_PROBE_URL`, `SPUL_PROBE_TOKEN`, `SPUL_SERVICE` | For a service with a probe: where its probe connects, the token that admits it, and the service's name (`ServiceProbeEnv`, [`probe.md`](probe.md)). |
| `NODE_OPTIONS`, `PYTHONPATH`, `RUBYOPT` and `RUBYLIB` | For a service with a probe: the existing value with the probe added, so it loads before the application. |
| `HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY` and `NODE_USE_ENV_PROXY` | Where its requests to other hosts go (see "Requests to the outside"). The first three in lower case too, which some libraries read. |
| `SPUL_OUTSIDE` | `open` in an open world; not set otherwise (see "Requests to the outside"). |
| `NODE_EXTRA_CA_CERTS`, `SSL_CERT_FILE`, `REQUESTS_CA_BUNDLE` and `CURL_CA_BUNDLE` | A file with the certificates the machine trusts and the one Spul made for this. |
| `OTEL_EXPORTER_OTLP_ENDPOINT` and the other `OTEL_` variables below | The run's OTLP receiver and the settings that keep spans flowing to it (see "Spans from OpenTelemetry"). |

A service reaches another through `SPUL_SERVICE_<NAME>_URL` and nothing
else, so every call between services passes through the world, whatever
language either is written in.

### The names an app has for an address

An app that is older than its Spul tests has variables of its own for where
its database and its other services are, and often one for each part. A value
in `env` takes them from Spul:

```toml
[services.shop.env]
DB_HOST = "${databases.shop.host}"
DB_PORT = "${databases.shop.port}"
DB_USERNAME = "${databases.shop.user}"
DB_DATABASE = "${databases.shop.name}"
PRICING_API = "${services.pricing.url}/v1"
```

| Reference | What it gives |
| --- | --- |
| `${services.<name>.url}` | The value of `SPUL_SERVICE_<NAME>_URL`: where the world passes a request on to that service. |
| `${services.<name>.host}`, `.port` | The parts of that URL. |
| `${databases.<name>.url}` | The URL of a database that the service names in `database`. |
| `${databases.<name>.host}`, `.port`, `.user`, `.password`, `.name` | The parts of that URL, with no percent-encoding left. `.name` is the database's name on its server. |

A value can hold any number of them, with other text around each. They work in
a service's `env`, for its `start` and its `workers`, and in the `env` of a
database's `migrate`, where the only one is that database itself. Spul sets
its own variables as well, whether or not `env` takes a value from them.

A reference to what is not there is a tool error before any service starts: a
service that `[services]` does not have or that is the service itself, a
database the service does not name, or another word at the end. So is a part
that the URL lacks, such as `.password`: no server of SQL that Spul runs asks
for one, so write any value there for an app that insists on it.

Only text that starts with `${services.` or `${databases.` is a reference. Any
other `${...}` reaches the app as it is written.

### Requests to the outside

An app also calls hosts that are nobody's service here: a mail provider, a
payment provider. Its libraries know their addresses, and it needs no setting
to be tested: a request to any other host passes through the world as every
request does ([`world.md`](world.md), "Services in the world"). A fixture or
the test's tape answers it by its own URL, such as
`https://api.postmarkapp.com/email`, and any other is refused, which fails
the test and names it. So a replayed test sends no customer an email. Only a
`pass_through` host and record mode reach the real network, each with the
capability it needs ([`agents.md`](agents.md)).

In an open world (no `[world]`, or `network = "open"`) nothing is refused.
The proxy records the requests and passes everything on, WebSockets too, and
`SPUL_OUTSIDE=open`, which is set only then, tells the probes to refuse
nothing. So a project whose service uses a remote database or mail server
runs as it does without Spul. The proxy passes tunnels on unread there, as a
client that trusts only its own certificates would fail otherwise, and
records each as a request with the method `CONNECT` and the URL
`tcp://<host>:<port>`.

In a gated world:

- Spul runs an HTTP proxy with an address of its own for each service, so it
  knows who called, and tells the service of it through the variables above,
  which the HTTP libraries of most languages read. It removes `ALL_PROXY`.
  What Spul sends on to the real network goes as the machine's own settings
  say.
- For `https`, the proxy answers in the host's name with a certificate signed
  by one that Spul makes afresh each time it starts, keeps in memory and
  never adds to what the machine trusts: only what Spul starts is told of it.
  The certificates are valid at any time a virtual clock can show. The file
  the variables name also has what the machine trusts and what the
  `NODE_EXTRA_CA_CERTS` that Spul was started with names. The real host's
  certificate is checked as usual when the world sends the request on.
- The proxy takes requests in tunnels, for `http` as well as `https`, and
  requests that name the whole URL. It speaks HTTP/1.1 and offers nothing
  else. A WebSocket to the outside is refused.
- It always accepts a tunnel, and refuses once it has read the request, by
  closing the connection. A library may try a tunnel that is refused again
  without end, and the refusal could not name the request.
- A service is not settled from when it asks for a tunnel until the first
  request in it is answered. A tunnel kept open afterwards is no work.
- A request joins the trace that its `traceparent` header names, which a
  probe adds.
- Some clients do not follow the variables: one that is given its own agent
  in Node.js, or its own file of certificates, as some payment libraries do.
  A probe makes its language's own HTTP library and the common clients use
  the proxy and trust its certificate then, too.
- The workers have the same variables. The commands that build the databases
  have a proxy that refuses everything. As their exit code says whether they
  worked, a refusal alone does not fail them, and the error of one that
  failed lists what was refused.
- A client that does not take the proxy's certificate, or that speaks
  something else in its tunnel (gRPC, for one) or says nothing for five
  seconds, as a mail client that waits to be greeted does, never sends a
  request that Spul can read. That is recorded as a connection the probe refuses is
  (below), so the test fails even when the app hides the error. At ports 80 and
  443 the client always speaks first, so one that is silent there is slow, and
  has twenty seconds. Time in which the whole machine stands still does not
  count.
- `npm_config_update_notifier=false` and `NO_UPDATE_NOTIFIER=1` are set where
  they are not, so tools do not ask for news of themselves in a test.

Requests to the machine itself do not go through the proxy, as they include
those to `SPUL_SERVICE_<NAME>_URL`. One to another local port is not seen by
the world.

Any other connection to another machine, by SMTP or by a client that goes
past the proxy, does not pass the world. A probe refuses it and sends
`blocked` with the host and port, which the daemon records as a `refused`
request, with the method `CONNECT` and the URL `tcp://<host>:<port>`: it
fails the test as any refused request does. `pass_through` does not open
these. A connection that a native library opens by itself, as libcurl or gRPC
does, the probe may not see. In a service with no probe such a connection is made and nobody sees
it, which is part of what the run's `service:<name> has no probe` declares.

## One causal timeline

Every event can carry an `origin` (`Origin`): the process it happened in
and the trace it belongs to.

- `process` is `browser` for the client in a browser, `spul` for Spul's
  own records, and `service:<name>` for a service.
- `trace_id`, `span_id` and `parent_span_id` are W3C Trace Context ids, so
  any language's HTTP stack, and any OpenTelemetry instrumentation already
  in the service, carries them without Spul's help.

Each user action (an event's `cause`) starts a trace. Its ids are derived,
not random, so that a run replayed with the same seed and the same causes
carries the same ids. Causes come from the client and can differ between
runs, which is why divergence never compares trace ids:

- `trace_id` is the first 32 hex digits of the SHA-256 of the UTF-8 text
  `spul.trace.v1\n<seed>\n<cause>`, where `<seed>` is the world's seed in
  decimal (`0` by default);
- the action's own span, the parent of each request the client sends for
  the action, is the
  first 16 hex digits of the SHA-256 of `spul.span.v1\n<seed>\n<cause>`.

With seed `0` and cause `a1` they are `a21624277586e6a45bcb144877366f07`
and `fa0a615d3301a694`; with seed `1234` and cause `a7`,
`b3d66dbcbdd898e39f0d0fa524616fef` and `2ac45da375abd8c8`.
`timeline::trace_context` in Rust and `traceContext` in `client/ts` compute
them.

The world adds `traceparent: 00-<trace_id>-<span_id>-01` to each request the
client sends for an action. A service probe reads it on each request the
service receives, keeps it in the runtime's async context
(`AsyncLocalStorage` in Node.js, `contextvars` in Python) and adds it to
every HTTP call the service makes while serving that request, so the
world sees each call between services with its trace. Every event the
probe records (`ServiceBody`: requests, queries and jobs) carries the
trace. Spans the services create themselves keep their own ids; only the
trace id is Spul's. A service without a probe carries the header only if
its own instrumentation does; otherwise the world records its calls with
an origin that has no `trace_id`.

Opening the app and moving the clock start a trace as an action does,
since a page's first requests and a timer's have causes too. Their cause
is `open-<n>` and `clock-<n>`, the run's `n`th such call; an action's is
its event's `seq`. Scrolling to an action's target and moving the pointer to
it come before that event is written, so what they lead to has the cause
`aim-<n>`, for the run's `n`th action call. A hover's pointer move is the
action itself, so it comes after the event and what it leads to has the
hover's own cause. A request keeps the cause it was
sent with through every redirect. In a world with `network = "open"` the
world does not see the client's requests before they leave, so they carry no
`traceparent`; their events name the trace all the same.

An event's `cause` is the action whose trace it carries, so an event a
service records with an action's `trace_id` has that action's `cause`. A
response has its request's, however late it comes. The network events the
world records for calls between services, and for a service's answers to
the client, name their bodies' blobs (`request_body`, `response_body`), so
that a changed answer is a changed event.

`timeline.diverge` follows the trace: when the first difference is in a
service, the report starts from what the test saw of it, such as the
total on screen, names its `process`, and `causes` lists the earlier
events in the same trace that differ too, down to the deepest, such as the
call to the pricing service and then the query behind it. See
[`diverge.md`](diverge.md).

### Spans from OpenTelemetry

A service that already uses OpenTelemetry joins with no code change: it is
the first rung for a service, before its probe. Spul points its SDK at an
OTLP receiver for the run (`OTEL_EXPORTER_OTLP_ENDPOINT` is
`http://127.0.0.1:<port>/otlp/<run>/<service>`, so the run and the service
are in the path, whatever name the service's SDK reports, and
`OTEL_EXPORTER_OTLP_PROTOCOL` is `http/protobuf`; the receiver takes
`http/json` too). It also sets `OTEL_TRACES_EXPORTER=otlp`,
`OTEL_TRACES_SAMPLER=parentbased_always_on`, so the sampled flag in the
`traceparent` Spul sends is honoured; `OTEL_BSP_MAX_EXPORT_BATCH_SIZE=1`,
so each span leaves as soon as it ends and waits for no timer, since the
clock may be stopped; and `OTEL_METRICS_EXPORTER` and `OTEL_LOGS_EXPORTER`
set to `none`. `env` cannot set any of these, nor `OTEL_SDK_DISABLED` or the traces-only
endpoint and protocol, which would override them.

Each span becomes a `span` event (`SpanBody`) whose origin is the
service's process and the span's own ids. Its `t` is the run clock when it
arrived, so it may sit after the events it describes; its place is given
by its trace instead. A root server span belongs under the request that
caused it, the Spul event whose span is its parent, and every other span
under its parent span. A span whose trace Spul did not start belongs to
the run but to no event. The requests that find a service ready are
Spul's own, so spans in their traces are left out, even those of work such
a request started that goes on after it.

Spans are detail, not evidence. They may be sampled, and their bounds come
from whatever clock the service's SDK reads (the virtual clock, under the
probe). So divergence skips them ([diverge.md](diverge.md)), history
assertions cannot match them, and no span is itself something to settle on.
The exporter's traffic goes straight to the receiver, outside the world.
With a batch of one the SDK sets no timer between exports, so there is none
for settling to wait for. A probe counts an export being sent as the outgoing
call it is, so settling waits until the receiver has answered it, which it
does at once. A service that sets a larger batch in its own code brings the
timer back, and its spans may then wait for the clock to move. Spans that arrive after `session.end` are dropped. A run that saw a
service only through its spans, with no probe, is declared
nondeterministic, so its report shows the case for adding the probe.

## Browserless sessions and API tests

`session.new` with `client: "none"` (`SessionClient`) and a `test` starts a
browserless session: no browser starts, the slice its test's world names
(`slice`, or in record mode the test's recording slice, [`world.md`](world.md))
runs as it would behind a browser, and the session's run records the same
streams except `tree` and `frame` (`Run.client` says so, and a fork starts
browserless too). Without a `test` it fails with `invalid_params`, since
nothing names the slice. A browserless session has no tree, so `app.open`,
`act.perform`, `tree.get`, `assert.state`, `app.lifecycle` and
`component.mount` fail with `invalid_params`. A snapshot it saves holds its
databases only, and only a browserless session starts from it.

`http.send` (`HttpSendParams`) sends one request to any service in the
slice from outside it, as a client of the slice would. It goes through the
world, which traces and records it, but it always reaches the service: it
is never answered from a tape or a fixture, and declared faults do not
apply to it, so the test checks the service and not a recording. Spul
records it on the action stream first (`HttpSentBody`, with the request as
given and the next action id as its `cause`), so its trace id follows the
rule above, every service event it leads to carries that trace, and
replay, `session.fork` and `session.promote` can send it again; promotion
writes `session.send(service, request)`. Spul sets `traceparent`, `host`
and `content-length` itself and rejects them in `headers`.

The call answers once the whole slice has settled (`HttpSendResult`):

- `answered`: the response, with its body as JSON when the content type is
  JSON (`application/json` or any `+json`) and parses, otherwise as text,
  or left out behind a handle when it is binary or too large;
- `pending`: the slice settled before the service answered, because it
  waits on the virtual clock. The response is recorded on the network
  stream when it comes, once the clock has moved;
- `failed`: the connection was refused or reset, which is the service's
  failure.

`assert.history` then checks what each service did. An `EventMatcher` on
the `service` stream names the process (`service:pricing`), the kind
(`request`, `query`, `job`), the phase, and the path (where `*` matches
any run of characters), job or database:

```json
{ "predicate": "once", "subject": { "stream": "service", "process": "service:pricing", "kind": "request", "phase": "received", "path": "/quote*" } }
```

### Unit tests in a world

A unit test keeps its own runner (Node's test runner, pytest). It starts a
browserless session, and the reply's `probe` gives the URL and token for
the runner's own processes: the runner sets `SPUL_PROBE_URL`,
`SPUL_PROBE_TOKEN` and `SPUL_SERVICE=test` and loads the probe as a
service does, through `NODE_OPTIONS` or `PYTHONPATH`, in the processes it
runs the tests in. The probe then puts them on the session's virtual
clock and seeded random numbers, their network calls go through the world
and its tapes, and their events carry the process `test`. Settling covers
them like any service, which is why `test` cannot name a service.

## Contracts between services

`contract.check` (`ContractCheckParams`, `ContractCheckResult`) checks a
service's contracts without running any client test, in either direction:

- `receiver`: each recorded request the service answered (tape entries
  whose provenance names it) is replayed against the service as it is
  now, starting from the world of the test that recorded it (its snapshot,
  databases included), with only that service running, whatever slice the
  test names, and its own calls answered from that test's tape. Redacted headers are filled from `redact.fill`, or left out.
  Each response is compared with the recording.
- `sender`: the service is started and sent its recorded requests as for
  `receiver`, and what is compared is each call it makes to another service
  as it starts and as it answers them. The tape answers each call with the
  entry it would in a test (step 3 of "Answering a request" in
  [world.md](world.md)), and the call is compared with that entry's
  request. A call that breaks the contract with
  that entry still keeps it if another entry on the tape with the same
  method and URL shows its whole shape: a tape does not say who called, and
  calls can change order. An entry shows nothing of a key it lacks, of a
  null, or of the items of an array it has empty.
  - The service's own responses are not compared.
  - A call the tape has no entry left for breaks the contract, since
    nothing says its receiver accepts it, and ends the check of that tape.
    Its finding names the entry of the request the service was answering,
    or of the first it is to be sent when it was still starting. Where the
    test's world declares faults it is a tool error instead, since a
    faulted call is never on the tape.
  - A call the service no longer makes breaks nothing, a call a fixture
    answers is not compared, and one it makes later, when a timer is due
    after its last answer, is not waited for.
  - `checked` counts the calls the tape answered. When it answered none on
    any tape, or the service does not answer a request, the check is a tool
    error: there is nothing to say of its calls.
  - A test that sends the service its requests itself (`http.send`) leaves
    none on its tape to send again, so such a tape is not checked in this
    direction.

An exchange keeps its contract when the status, for a response, is the
same and the new body keeps the recorded body's shape: every key the
recorded JSON had is still there with the same JSON type, and new keys are
allowed. `null` on
either side matches any type; an array's items are compared with the
shape of the recorded array's first item, and an empty array on either
side matches any array. Values may differ, and redacted values compare as
equal. A body that is not JSON keeps its contract when its media type is
the same. Each exchange that breaks its contract is a `ContractFinding`
naming its tape and entry, the side that changed and the first place the
shapes differ, with both bodies by blob hash where they are not empty. A
failed check is a fail, reported before any client test runs.

## Changing it

The tables, the variables Spul sets and the trace id rule change only in a
contract pull request, with the schema, the Rust types in
`crates/spul-protocol` and the TypeScript types in `client/ts` together.
