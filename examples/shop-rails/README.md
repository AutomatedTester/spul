# The coffee shop, in Rails

One of the shops of [`examples/shop`](../shop/README.md), which says what they
all do. This one is a Rails 8.1 application as `rails new` makes it: Hotwire
over an import map, Propshaft, Minitest and fixtures, with Postgres for its
data and [Solid Queue](https://github.com/rails/solid_queue) for its jobs.
Receipts go out through [Postmark](https://postmarkapp.com).

## Working on it

It needs the Ruby in `.ruby-version` and a Postgres server. `PGHOST`, `PGPORT`,
`PGUSER` and `PGPASSWORD` say where Postgres is, if it is not where `psql`
would look.

```sh
bin/setup       # gems, the databases and their seeds, then the server on port 3000
bin/rails test  # its own tests
bin/ci          # those, the style and the security checks
```

In development, jobs run inside the web server, and `/rails/mailers` shows the
receipt.

## Where things are

- `app/models/quote.rb` works out what a basket comes to, in whole pence.
- `app/models/checkout.rb` is the delivery form and the card, up to the order
  they become, and `Order.place` makes that order, once for each basket.
- `app/jobs/receipt_job.rb` sends the receipt, and tries again ten minutes
  later when that fails.
- `config/locales/en.yml` has what is said when something is wrong with a form.
- `db/seeds.rb` has the catalogue, the discount codes and Sam. It can be run
  again.

## Running it in production

```sh
export RAILS_ENV=production
bin/rails assets:precompile
bin/rails db:prepare
bin/rails server
bin/jobs
```

| Variable | |
| --- | --- |
| `SECRET_KEY_BASE` | Signs cookies. `bin/rails secret` makes one. |
| `DATABASE_URL`, `CACHE_DATABASE_URL`, `QUEUE_DATABASE_URL` | The shop's data, its cache and its jobs, each a database of its own. |
| `POSTMARK_API_TOKEN` | The Postmark server that sends receipts. |
| `SHOP_SSL` | `false` where the shop is reached over plain HTTP. Otherwise it redirects to HTTPS, and its cookies need it. |
| `PORT` | 3000 if not set. |

Once the assets are precompiled, Rails serves those everywhere, in development
and in the tests too, and no longer what you change. `bin/rails assets:clobber`
removes them.

## On Windows

It runs as it does elsewhere, with these differences:

- Commands in `bin` are started with Ruby: `ruby bin/rails server`. `bin/setup`
  and `bin/ci` start others themselves, so run what they do one by one:
  `bundle install`, `ruby bin/rails db:prepare` and `ruby bin/rails server`.
- Windows cannot fork, so Puma runs as one process (leave `WEB_CONCURRENCY`
  unset), and Solid Queue runs its workers in threads:
  `SOLID_QUEUE_SUPERVISOR_MODE=async`.
- Its tests run one after another, and not side by side.
