# Projects fresh from their starters

Spul has to work on a project as its framework makes it, with nothing changed.
Each night (`.github/workflows/starters.yml`), on Linux and Windows, this runs
each framework's own starter command in an empty directory, then in the project
that comes out:

1. `spul build run`, which has to build the project,
2. `spul build run` again, which has to skip a JavaScript project,
3. `spul test run --selection all`, which has to run the tests the starter wrote,
   all of them and by name.

`src/starters.ts` lists the starters: Vite's for React, Vue and Svelte, Vue's
own, SvelteKit, Next.js, Nuxt, Angular and NestJS, each with npm, pnpm and Yarn,
and Rails, Django and FastAPI. To run one:

```sh
cargo build -p spul
SPUL_BIN=$PWD/target/debug/spul node starters/src/main.ts run vite-react --manager pnpm
```

Django and FastAPI need `uv`, and Rails needs Ruby and installs its gem there.

- **No tests.** Many starters write none. The result then says so and why, and
  a starter that begins to write one fails until its entry names it, even when
  Spul does not see the test. Rails
  runs a second time with a scaffold, the next step in its guide, whose tests
  are Rails' own.
- **Versions.** The starters have fixed versions, so a new one is tried when
  someone changes `src/starters.ts`. What a starter installs is the newest it
  allows, as it is for anyone who runs it. When a build fails, or the tests of
  a starter that has some, the result says whether the same command works
  without Spul. Yarn is Yarn 1, which `npm install -g yarn` gives; later ones are
  not tried here.
- **Downloads.** A project whose making fails is made again from nothing, up to
  three times, so that a busy server is not a failed night. That is before Spul
  runs. What Spul does is never tried again.
- **FastAPI** has `fastapi-new`, by its own makers. It writes what FastAPI's
  tutorial has people do by hand.
- **Django**'s `startproject` writes no build file, so the project is made with
  `uv init` first.
