# Adopting Spul

An app adopts Spul one rung at a time, and each rung pays off without the
next.

| Rung | What you add | What the app must provide | What you gain |
| --- | --- | --- | --- |
| 1: Record | [Your WebDriver suite, run by `spul record`](#record-the-suite-you-have) | Nothing | A timeline of every run, and the live view |
| 2: Probe | Spul's probe in the page, and tests moved to Spul's client one by one | Nothing, unless it has background work of its own to declare | Tests that know when the app is settled, with no waits or retries |
| 3: Network | Tapes, recorded once and then replayed | A back end that tapes can stand in for | Runs that do not need live services |
| 4: Clock and data | A virtual clock, and a saved starting state for each test | Time read through the platform's own calls | Runs that repeat exactly, and the first divergence when one fails |
| 5: Impact graph | Nothing for Cargo, npm workspaces, Python projects and Ruby projects with a `Gemfile`, which Spul reads as they are | A build that can say what depends on what, and [service addresses read from the environment](#service-addresses-come-from-the-environment) | Only the tests a change reaches, and what the change leaves untested |

## Record the suite you have

`spul record` runs the browser tests you have, as they are, and records each
browser session they open. The one change is in their settings: they have to
open their sessions at the address in `SPUL_WEBDRIVER_URL`, which Spul sets for
the command. [Coming from Selenium](coming-from-selenium.md) has the lines for
Selenium. [Cypress](coming-from-cypress.md) needs no change, and is recorded in
Firefox. In WebdriverIO the settings are in `wdio.conf.js`:

```js
const spul = process.env.SPUL_WEBDRIVER_URL && new URL(process.env.SPUL_WEBDRIVER_URL);

export const config = {
  // your settings, as they were, and last:
  ...(spul && { protocol: "http", hostname: spul.hostname, port: Number(spul.port), path: "/" }),
};
```

Without the variable nothing changes, so the suite still runs by itself. To
record it:

```sh
spul record -- npx wdio run wdio.conf.js
spul view
```

The live view then shows each session: every command, request and console
message, with a picture after each navigation, click and typed text. The exit code is the
suite's own, or 3 when the suite passed but its recording is missing or not
complete.

- **Spul starts the browser**, the one that `SPUL_BROWSER` names (Chrome unless
  you say `edge` or `firefox`), so `browserName` has to be the same. Edge's
  `browserName` is `MicrosoftEdge`. Your other capabilities, such as
  `goog:chromeOptions`, still count. With `--grid`, the browsers are
  [your Selenium Grid's](coming-from-selenium.md#on-a-selenium-grid) instead.
- **A run is a session, not a test.** WebdriverIO opens one for each spec file.
  Spul is not told which test failed, so when the suite fails, all of its runs
  are marked as failed.
- **Nothing is held still.** The page has no probe and the clock is real, so two
  runs of a test differ. Finding the first divergence starts at rung 2, and
  [Coming from WebdriverIO](coming-from-webdriverio.md) says how to get there.
- **A recording holds what the tests typed**, passwords included. It stays in
  `target/spul/timelines` on your machine until you delete it.

A Playwright suite cannot be recorded. [Coming from
Playwright](coming-from-playwright.md) says how to move its tests.

## Tests run side by side

Each test has services of its own, with a copy of each database, and nothing one
test does reaches another. So test files run at the same time.

For that, each service needs a port that no other test has. Spul finds a free one
and gives it to the app, in the place the app takes its port from now:

| The app has its port from | Write in `spul.toml` |
| --- | --- |
| `PORT` | nothing |
| another variable | `env = { APP_PORT = "${port}" }` |
| its command | `start = ["node", "server.js", "--port", "${port}"]` |
| its own code | `port = 3000`, the same one |

With `port`, the tests that run that service take turns. Let the app read its port
from `PORT` to have them run side by side.

No test needs to know the port. The app is at `http://<service>/` in every one. Where
a page or a mail has the app's own address, such as `http://localhost:23041/reset`,
what Spul records has `http://<service>/reset`. A port with no host before it stays,
so a page that shows only "23041" differs from one run to the next.

In Chrome and Edge, up to eight tests that run at the same time share one browser,
each with cookies, storage and a network of its own. So each more takes little
memory. In Firefox each has a browser to itself, and so has a test that records a
tape.

The tests of components run side by side too.

A browser has one clipboard for all its tests. So a test that pastes what it copied
needs a browser to itself: give it `"clipboard-read" = "granted"` in the `permissions`
of its `device`.

Spul runs half as many test files at once as the machine has cores, which leaves the
other half for your app and the browser. On Linux it runs fewer when there is little
memory: one for each 512 MB that is free. The tests in one file always run in order.
To choose the number yourself:

```sh
npx spul test --workers 4
```

To keep it for everyone, put `--test-concurrency=4` after `node --test` in your `test`
script, or 1 to run the files one by one. `--workers` goes before what the script says.

Vitest and Jest take the number from `--workers` too. Without it they run as many as
they would without Spul, and so do other test runners, which `--workers` does not
change.

In Firefox each test starts a browser of its own, which took about 550 MB for each
test at once when we measured it with a small app. Run no more files at once than the
machine has cores: on 4 cores, eight took longer than four, and longer than one.

## Service addresses come from the environment

**A rule of rung 5:** the app and its tests read the address of each service
they use (a database, an API, a queue) from an environment variable. None is
written in the code.

This is the rung where Spul runs code it has broken on purpose.
`spul gaps --unverified` breaks each Python, Ruby, JavaScript or
TypeScript function and each Vue or Svelte component you changed, in a copy of the
repository, and runs the tests it
reaches to see whether one notices. What it broke may be the check that stops
a test from deleting something. The files are a copy, but the services are the
ones your tests always use.

An address that comes from a variable can be changed for a while. One that is
written in the code cannot, and the broken code reaches that service.

The app keeps its own names for those variables. Where Spul starts its
services, say in `spul.toml` what each one holds, even a part of an address:

```toml
[services.shop.env]
DB_HOST = "${databases.shop.host}"
DB_PORT = "${databases.shop.port}"
PRICING_API = "${services.pricing.url}/v1"
```

### Using other services

Set the variables, then build and test before you look for gaps. This shows
that the other services work, with your tables in them, before anything is
broken:

```sh
export DATABASE_URL=postgres://localhost/scratch
spul build
spul test --affected
spul gaps --unverified --base trunk
```

`--base` is the branch or commit you started from. `spul build` is needed
where a build writes an address into its output, such as a web page: what was
built before keeps the old one. Build again once the variable is gone.

With `--daemon`, the tests get the environment that daemon was started with,
and a variable on `spul gaps` changes nothing. Leave `--daemon` out, or stop
the daemon and start it with the variable set:

```sh
DATABASE_URL=postgres://localhost/scratch spul up
```

### What a variable does not reach

Change these where they are set:

- **A server that is already running**, such as one from `npm run dev` or
  Docker. It keeps the database it was started with. Start another, and give
  your tests its address.
- **A script that sets the variable itself**, such as
  `"test": "API_URL=http://live node --test"`.
- **A service in `spul.toml`.** Its `env` table wins. `DATABASE_URL` is set
  only by its `database`, to a Postgres that Spul starts for the run.
- **A `.env` file whose loader is told to override.** Otherwise a variable
  that is already set wins: so it is with Node's `--env-file` and
  `process.loadEnvFile`, and with `python-dotenv`. The file is copied with the
  repository even if git ignores it, and a full path in it still names the
  original file.

### Changing code that has an address in it

Before:

```js
const db = connect("postgres://db.internal/shop");
```

After:

```js
const url = process.env.DATABASE_URL;
if (!url) throw new Error("set DATABASE_URL");
const db = connect(url);
```

In Python, `os.environ["DATABASE_URL"]` does the same, and fails when it is
not set.

Do not fall back to a live address when the variable is missing: with its name
misspelt on the command, the tests would use that address without a word. A
`.env` file is such a fallback too, so name only services there that broken
code may reach.

## Setting up an app in a web framework

`spul init` looks for the web apps in your repository and works out what each one
needs in `spul.toml`: how its server and workers start, its Postgres database
and the command that migrates it, or the directory its build is served from. It
knows Next.js, Nuxt, React, Vue and Svelte with Vite, Angular, NestJS, Express,
Django, FastAPI, Flask and Rails.

```sh
npm install --save-dev @spul/test
npx spul init
npx spul test
```

In a project with no `spul.toml`, it writes the file and has git ignore
`target/spul/`. Read the comments in `spul.toml`: they name what your files do
not settle, such as a variable the app cannot start without. For one app that
runs on Node.js or is built with it, it also builds the app, opens it in a
browser, and writes a test of something on its front page, with a `test` script
that runs it. It is left out where the package has a test script or
files in `e2e/` already. `--no-test` leaves it out too, and then nothing is
built or opened.

A `spul.toml` that is there is yours: `spul init` prints what it would add, and
`spul init --config` adds it at the end. An app that the file names already is
left alone, so run it again when you add one.

## Agents that work on your project

`spul init` writes what a coding agent needs to use Spul well: skills in
`.agents/skills/`, which most agents read, and a short block of rules in
`AGENTS.md`. Where there is a `.claude/` directory it writes skills and
subagents there too, and points `CLAUDE.md` at `AGENTS.md`. `--agents` picks
which. Commit what it writes.

Run it again after you upgrade Spul. It rewrites only its own block in
`AGENTS.md` and the files it wrote. A skill you changed is yours: it is kept
and named, and deleting it brings Spul's back. `spul init --check` writes
nothing and exits 1 when something is out of date, for CI.

## Finding out why a run is slow

Name a new file outside your sources, run what is slow, and ask where its time
went:

```sh
SPUL_TIMINGS_FILE=/tmp/run.jsonl spul test --affected
spul timings /tmp/run.jsonl
```

It splits the time between your build and test commands, the calls your tests
make (starting a session, an action), and Spul itself. Then it lists what took
longest, with how often it ran and how many round trips to the browser a call
made. Calls that one daemon answers at the same time each count the others'
round trips. A daemon you started yourself has to have the variable when it
starts; stop it before you ask, or what it was still doing is missing.
