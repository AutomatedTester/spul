# The shop in Nuxt

[The shop](../shop/README.md) as a Nuxt 4 app, begun with `create-nuxt`. It is
the whole shop: the pages, rendered on the server and then live in the
browser, the API they call, a Postgres database and the job that sends
receipts, all in one server process.

| Part | Here | What it is |
| --- | --- | --- |
| Pages | `app/pages`, `app/error.vue` | One for each address, and one for the addresses there is nothing at |
| Components | `app/components` | What the pages are made of, on [Nuxt UI](https://ui.nuxt.com) |
| Composables | `app/composables` | This browser's basket, and the ways to change it |
| Shared | `shared/utils` | The checkout form's schema (Zod) and how money and dates read, for the pages and the server |
| API | `server/api` | A route for each call. The basket's id is in an `httpOnly` cookie |
| Services | `server/services` | What the routes do, on a database they are given |
| Database | `server/database` | The [Drizzle](https://orm.drizzle.team) schema, and the migrations drizzle-kit writes from it. The second one adds the catalogue, the codes and Sam's cards |
| Receipts | `server/services/receiptQueue.ts`, `server/utils/jobs.ts` | A [pg-boss](https://pgboss.io) queue in the same database, worked by the server itself. A receipt is queued in the transaction that places its order, and tried again ten minutes after it fails, up to five times |

## Working on it

It uses pnpm, which Corepack runs at the version `package.json` names. Node.js
25 and later come without Corepack: `npm install -g corepack` first. It is a
project of its own, not one of the repository's npm workspaces.

```sh
corepack enable
pnpm install
cp .env.example .env    # DATABASE_URL: an empty Postgres database
pnpm db:migrate
pnpm dev                # http://localhost:3000
pnpm lint
pnpm typecheck
pnpm build
pnpm start              # the built server, which does not read .env
```

After a change to `server/database/schema.ts`, `pnpm db:generate` writes its
migration.

| Variable | Default | What it is |
| --- | --- | --- |
| `DATABASE_URL` | required | The Postgres database |
| `PORT` | 3000 | Where the built server listens |
| `NUXT_MAIL_URL` | none | A mail provider that takes a `POST` of `{to, subject, text}`. Without one a receipt goes to the log |
| `NUXT_COOKIE_SECURE` | `false` | `true` where the browser reaches the shop over HTTPS |

`GET /healthz` answers 200 once the database does and receipts can be queued.

## Its tests

```sh
pnpm test                    # both kinds
pnpm test --project unit
pnpm test --project nuxt
```

`test/unit` tests the services on a real Postgres,
[PGlite](https://pglite.dev), which runs inside the test and needs nothing
installed. It has one connection, so what two requests do at the same moment is
not tested there. `test/nuxt` opens the pages in Nuxt's own test environment, with the
server's answers made up.
