# Supported frameworks

Spul runs on a project as its framework's own starter lays it out. To show it,
one small shop is written in each web framework below, and one end-to-end
suite runs unchanged on all of them ([examples/shop](../examples/shop/README.md)).
Frameworks for servers have a small API instead, which takes a shop's returns,
and a suite of its own ([samples](../probe/conformance/samples/README.md)).

A guide for each says what Spul finds in such a project, what you add, and what
Spul follows in it:

- Web frameworks: [Next.js](frameworks/next.md), [Nuxt](frameworks/nuxt.md),
  [React](frameworks/react.md), [Vue](frameworks/vue.md),
  [Angular](frameworks/angular.md), [Rails](frameworks/rails.md),
  [Django](frameworks/django.md) and [FastAPI](frameworks/fastapi.md).
- Frameworks for servers: [Express](frameworks/express.md),
  [Express on MongoDB](frameworks/mongoose.md),
  [NestJS](frameworks/nestjs.md) and [Flask](frameworks/flask.md).

**Mobile is not available yet.** Spul tests apps in a browser and the services
behind them. It does not test apps for iOS or Android.

The tables are what CI tested, where and how often: on "each change" to Spul that
can affect it, or "each night". An earlier version that is still supported has a
row of its own where it is tested too. A framework or a version that is not here
may well work, but nothing shows that it does.

<!-- From what CI ran, by examples/shop/scripts/frameworks.ts: do not edit. -->

| Framework | Version | With | Its own tests | Linux, Chrome | Linux, Firefox | Windows, Chrome | Windows, Firefox |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Next.js | 16.5 | React 19.3, Drizzle 0.45, pg-boss 12.43 | Vitest 5.1 | each change | each change | each change | each night |
| Nuxt | 4.7 | Vue 3.5, Drizzle 0.45, pg-boss 12.43 | Vitest 5.1 | each change | each change | each change | each night |
| React | 19.3 | Vite 8.4, React Router 8.5, TanStack Query 5.108 | Vitest 5.1 | each change | each change | each change | each night |
| Vue | 3.5 | Vite 8.4, Vue Router 5.7, Pinia 4.1 | Vitest 5.1 | each change | each change | each change | each night |
| Angular | 22.3 | Angular Material 22.3, RxJS 7.8 | Vitest 5.1 | each change | each change | each change | each night |
| Angular | 21.2 (previous) | Angular Material 21.2, RxJS 7.8 | Vitest 4.0 | each night | not tested | not tested | not tested |
| Rails | 8.1 | turbo-rails 2.0, Solid Queue 1.7 | Minitest 6.1 | each change | each change | each change | each night |
| Rails | 8.0 (previous) | turbo-rails 2.0, Solid Queue 1.7 | Minitest 6.1 | each night | not tested | not tested | not tested |
| Django | 6.1 | django-htmx 1.29, Gunicorn 27.0 | Django's own | each change | each change | each change | each night |
| Django | 5.2 (previous) | django-htmx 1.29, Gunicorn 27.0 | Django's own | each night | not tested | not tested | not tested |
| FastAPI | 0.168 | SQLModel, Procrastinate 3.12 | pytest 9.2 | each change | each change | each change | each night |

| Framework | Version | With | Its own tests | Linux | Windows |
| --- | --- | --- | --- | --- | --- |
| Express | 5 | pg 8 | node:test | each change | each change |
| Express | 5 | Mongoose 9 | node:test | each change | each change |
| NestJS | 12 | TypeORM 1 | Vitest 5 | each change | each change |
| Flask | 3 | SQLAlchemy 2 | pytest 9 | each change | each change |

On Windows:

- Rails runs its own tests in one process, as Windows cannot fork.
- Django runs behind Uvicorn, as Gunicorn does not run there.

<!-- The end of what CI ran. -->

A CI job that passes records what it tested and the versions that were
installed, and a last job compares the records with the table. When they
differ that job fails and prints the table that belongs here.
