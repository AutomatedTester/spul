# The samples

One small API in several server frameworks, each written as a team that uses
the framework would write it: laid out as its starter lays it out, with the
libraries usual there, its own migrations and its own tests. They show that
Spul works on such a project as it is. What breaks is fixed in the probe or in
Spul, never worked around in a sample.

| Sample | Framework | Database | Port |
| --- | --- | --- | --- |
| `express` | Express, zod, pino, axios | `pg`, migrations by node-pg-migrate | 4020 |
| `mongoose` | Express, zod, pino, axios | MongoDB by Mongoose, its indexes by a script | 4023 |
| `nest` | NestJS, class-validator, `@nestjs/axios` | TypeORM and its migrations | 4021 |
| `flask` | Flask, marshmallow, requests, waitress | Flask-SQLAlchemy on psycopg, Flask-Migrate | 4022 |

## What the API does

A shop's customers send orders back. A return is stored, and a label for its
parcel booked with a carrier, whose API is another company's.

| Request | Answer |
| --- | --- |
| `POST /returns` with `order`, `email`, `reason` (`damaged`, `unwanted` or `wrong_item`) and `items` (`sku`, `quantity`) | 201 and the return; 409 while the order has another under way; 400 when it is not valid or has a field the API does not know |
| `GET /returns?order=N` | `{"returns": [...]}`, the newest first |
| `GET /returns/N` | the return, or 404 (or 400 when `N` is no number) |
| `POST /returns/N/label` | the return, its label booked again; 502 while the carrier is down |
| `POST /returns/N/received` | the return, `received`; 409 when no parcel is awaited |
| `GET /healthz` | 200 once the database answers |

The carrier (`CARRIER_URL`) is asked again twice when it does not answer. If it
stays down the return stands, as `label_pending`. Times are ISO 8601.

## How they are tested

- Each has its own tests, with its framework's own tools: `npm test -w
  @spul/sample-express`, or `spul test run --selection all --filter
  py:sample-flask`.
- `suite` is one suite that runs unchanged against each of them through Spul,
  with the services, databases and slices in `spul.toml`. The carrier is a
  fixture there. `spul test run --selection all --filter npm:@spul/samples`
  builds what it needs and runs it; it needs Postgres's programs, and
  `mongod`.
- The conformance suite runs on each framework too (`../src/probes.ts`). `conformance/`
  in a sample is the app itself with the paths of `../fixtures/README.md`
  added, so every request passes through the app's own middleware.
