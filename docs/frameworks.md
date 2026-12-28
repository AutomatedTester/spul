# Supported frameworks

Spul runs on a project as its framework's own starter lays it out. To show it,
one small shop is written in each web framework below, and one end-to-end
suite runs unchanged on all of them ([examples/shop](../examples/shop/README.md)).
Express, NestJS and Flask are tested by a small API written in each
([the samples](../probe/conformance/samples/README.md)).

The tables are what CI tested, where and how often: on "each change" to Spul,
or "each night". An earlier version that is still supported has a row of its
own where it is tested too. A framework or a version that is not here may well
work, but nothing shows that it does.

<!-- From what CI ran, by examples/shop/scripts/frameworks.ts: do not edit. -->

| Framework | Version | With | Its own tests | Linux, Chrome | Linux, Firefox | Windows, Chrome | Windows, Firefox |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Next.js | 16.5 | React 19.3, Drizzle 0.45, pg-boss 12.43 | Vitest 5.1 | each change | each change | each change | not tested |
| Nuxt | 4.7 | Vue 3.5, Drizzle 0.45, pg-boss 12.43 | Vitest 5.1 | each change | each change | each change | not tested |
| React | 19.3 | Vite 8.4, React Router 8.5, TanStack Query 5.108 | Vitest 5.1 | each change | each change | each change | not tested |
| Vue | 3.5 | Vite 8.4, Vue Router 5.7, Pinia 4.1 | Vitest 5.1 | each change | each change | each change | not tested |
| Angular | 22.3 | Angular Material 22.3, RxJS 7.8 | Vitest 5.1 | each change | each change | each change | not tested |
| Rails | 8.1 | Turbo 2.0, Solid Queue 1.7 | Minitest 6.1 | each change | each change | each change | not tested |
| Django | 6.1 | htmx 1.29, Gunicorn 27.0 | Django's own | each change | each change | each change | not tested |
| FastAPI | 0.168 | SQLModel, Procrastinate 3.12 | pytest 9.2 | each change | each change | each change | not tested |

| Framework | Version | With | Its own tests | Linux | Windows |
| --- | --- | --- | --- | --- | --- |
| Express | 5 | pg 8 | node:test | each change | each change |
| NestJS | 12 | TypeORM 1 | Vitest 5 | each change | each change |
| Flask | 3 | SQLAlchemy 2 | pytest 9 | each change | each change |

On Windows:

- Rails runs its own tests in one process, as Windows cannot fork.
- Django runs behind Uvicorn, as Gunicorn does not run there.

<!-- The end of what CI ran. -->

A CI job that passes records what it tested and the versions that were
installed, and a last job compares the records with the tables. When they
differ that job fails and prints the tables that belong here.
