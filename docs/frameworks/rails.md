# Rails

Spul runs a Rails app in production mode, with its job runner and all its
databases, and moves their clocks together. [The table](../frameworks.md) says
which versions CI tests, and where. The app it tests is [a
shop](../../examples/shop-rails/) as `rails new` makes one: Hotwire, an import
map, Propshaft and Solid Queue.

## What `spul init` writes

`spul init --config` adds this to `spul.toml` for that shop:

```toml
[services.shop-rails]
start = ["ruby", "bin/rails", "server"]
runtime = "ruby"
port = 4001
ready = "/up"
env = { RAILS_ENV = "production", SECRET_KEY_BASE_DUMMY = "1", SOLID_QUEUE_SUPERVISOR_MODE = "async" }
workers = [["ruby", "bin/jobs"]]
database = "shop-rails"

[databases.shop-rails]
engine = "postgres"
also = { CACHE_DATABASE_URL = "cache", QUEUE_DATABASE_URL = "queue" }

[databases.shop-rails.migrate]
command = ["ruby", "bin/rails", "db:prepare"]
env = { RAILS_ENV = "production", SECRET_KEY_BASE_DUMMY = "1" }
inputs = ["Gemfile.lock", "config", "db"]

[slices.shop-rails]
services = ["shop-rails"]

[world]
slice = "shop-rails"
```

- **`workers`** is there because the app has `bin/jobs`.
- **`also`** has the other databases that `config/database.yml` names for
  production.
- **`ready`** is Rails' own health check, when your routes have it.

## What to add

- **Postgres**, 13 or later, installed on your machine. Spul starts a server of its
  own from it. If it does not find it, set `SPUL_POSTGRES_BIN` to its `bin`
  directory.
  An app on SQLite, as `rails new` makes one, needs no server. `spul init` writes
  `engine = "sqlite"` and `url = "sqlite3:{path}"` for it, and each test gets a copy
  of every file.
- **The assets.** In production, Rails serves what is in `public/assets`, and Spul
  does not put it there. Before you test, and after a change to them:

  ```sh
  RAILS_ENV=production SECRET_KEY_BASE_DUMMY=1 bin/rails assets:precompile
  ```

- **Plain HTTP.** Tests open `http://`, so `force_ssl` must be off for them. The shop
  reads that from a variable, which the service's `env` sets with
  `SHOP_SSL = "false"`.
- **What your seeds and models decide.** `db:prepare` runs your seeds. If they use
  your models, add `app/models` to `inputs`.
- **An answer for each outside service**, as a test reaches no other host:

  ```toml
  [world.fixtures.postmark]
  match = { method = "POST", url = "https://api.postmarkapp.com/email" }
  response = { json = { ErrorCode = 0, Message = "OK" } }
  ```

## What Spul follows

- **Requests** that Puma serves, and **queries** through `pg` and `sqlite3`.
- **Active Job**, on Solid Queue and other queues, and **Sidekiq** 7 and 8. Sidekiq
  needs a Redis database in `[databases]` and its command in `workers`.
- **Retries.** A job that is to be tried again in ten minutes runs as soon as the
  test moves the clock ten minutes on. Nobody waits for them.
- **Calls to other hosts** through `Net::HTTP`, which Faraday, HTTParty and
  Stripe's library use. Those of HTTPX, Excon and Typhoeus are not followed yet.

## Good to know

- It needs Ruby 3.3 or later.
- `spul test` runs `bin/rails test:all`, or `bin/rails spec`, against the Postgres
  server that you have running.
- **On Windows** nothing can fork, so Rails runs its own tests in one process, and
  `SOLID_QUEUE_SUPERVISOR_MODE` has Solid Queue work in threads. Redis has no build
  for Windows, so Sidekiq has not been tried there.
