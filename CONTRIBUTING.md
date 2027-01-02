# Contributing to Spul

## Test first

Every behaviour lands with its test written first. A typical change is two
commits: `test: ...` adds a failing test, then `feat: ...` or `fix: ...`
makes it pass. Reviewers check that the test fails without the change.

## The spec is the source of truth

`spec/protocol.schema.json` and `spec/timeline.schema.json` define every
message. To change the protocol:

1. Change the schema and add or update an example in `spec/examples/`
   (and a rejected one in `spec/examples/invalid/` where it helps).
2. Run the tests: the Rust round-trip tests and the TypeScript schema tests
   fail until the types in `crates/spul-protocol` and `client/ts` match.
3. Update the types.

Contract changes go in their own small pull request, because all other
work builds on them.

## The changelog

A change that people who use Spul will notice adds a line to
[CHANGELOG.md](CHANGELOG.md), under `## Unreleased`: what they can do now, or what
is fixed, in their words and not the code's. A change that breaks something
[that Spul promises to keep](docs/versions.md) goes under `### Breaking changes`
there, with what to do about it. A section has no heading above `###`, and full
addresses for links, as a release on GitHub shows it by itself.

## Running everything

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo build -p spul

npm ci
npm run typecheck
./target/debug/spul build rb:shop-rails   # the Rails shop's gems, for npm run build; it needs the Ruby in its .ruby-version
npm run build
./target/debug/spul build py:checkout-pricing   # the checkout's pricing service, which its npm tests run
SPUL_BIN=$PWD/target/debug/spul npm test
```

Or let Spul do it, as CI does: build `spul` with cargo (CI builds it with
`--release`), then

```sh
SPUL_BIN=$PWD/target/debug/spul ./target/debug/spul ci
```

`spul ci` builds every Cargo, npm, Python and Ruby target, runs every test (an npm
package is built again before its own), then runs the static checks: `cargo
fmt --check`, clippy with warnings denied, doctests (nextest skips them), each npm package's `typecheck` script, a parse of each Ruby project's files and
`python -m compileall` over each Python project. A Python project is any
directory whose `pyproject.toml` has a `[project]` table; Spul builds it
the way Python projects are built, with no `package.json`: a virtual
environment at `.venv` in the project (`SPUL_PYTHON` picks the interpreter
that creates it), `pip install -e '.[test]'` (only the requirements, for a
project with no `[build-system]`), or `uv sync --locked` for one with a
`uv.lock` beside its `pyproject.toml` (a member of a uv workspace has none, and
is installed with pip), and its tests run with pytest, which is
installed there when the project does not require it. A Django project, with
`manage.py` beside its `pyproject.toml`, that does not require pytest runs
`manage.py test` instead, with its own test runner. A Ruby project is any
directory with a `Gemfile`: `bundle install` builds it (`SPUL_RUBY` picks the
interpreter), and its Minitest tests and RSpec examples run with its own
command, such as `bin/rails test:all`, `rake test` or `rspec`. `spul test`
runs them too, except with `--affected`, or with a `--filter` that names what
to keep.

A JavaScript project is the repository's root, when it has a `package.json`,
and any directory below with a `package.json` and a lockfile of its own, but
not under `fixtures`, `__fixtures__` or `testdata`. It is one package, or the
packages its workspaces list (`workspaces` in `package.json`, or `packages`
in `pnpm-workspace.yaml`); the root of a workspace is one of them only when
it lists `.`. Its scripts run with the package manager that `packageManager`
names, or else the one whose lockfile it has: `build`, then `test` (or
`test:unit`), and `typecheck` (or `type-check` or `check-types`). Projects
below the root that share a name with another are called by their place too, as
`npm:app@examples/one`.
A project with a lockfile and nothing installed gets what the lockfile says
first, with `npm ci` or its like; installing after a later change is yours.
`node:test`, Vitest, Jest and Angular's `ng test` report each test by name,
Vitest and Jest as `<package>::<file> > <suite> > <test>`: Spul has them write
a report beside what they print, whatever the script calls them through, with
nothing to set up. Where that would take the place of a reporter with options of
its own, or of a report the project writes, the package passes or fails as a
whole, as with any other test script.

A package's hash covers its files, less what tools write there: the
directories frameworks are known for (`dist`, `.next`, `.nuxt`, `.output`,
`.angular`, `.svelte-kit`, `coverage` and the like) and the directories a
`.gitignore` names without a pattern (`/build`, `src/generated/`). Those
count as what its build writes, so a fixture that serves one waits for the
build. It also covers the files its imports reach elsewhere in the repository by
path, or by an alias from `paths` in `tsconfig.json` or `imports` in
`package.json`. Name anything else it reads as `inputs` in `spul.toml`.

`spul build` skips an npm package that is as its last build from the same
inputs left it. Those are the inputs in the build graph: a build that also
reads a file outside its package, or an environment variable, needs it
declared in `spul.toml`. `spul test --filter <package>` builds it anyway.

`--filter` keeps the targets whose id contains its text: several with commas
between them, less those of a term that starts with `!`. A target's own
checks, such as a package's `typecheck`, go with it. A filter of only `!`
terms, such as `!cargo:`, keeps everything else, and also runs the checks that
are of no one target (`cargo fmt`, clippy and the doctests), so `spul ci
--filter` can split the work between machines and leave nothing out. It builds only the targets it keeps and what they depend
on, by the build graph. A filter that keeps no target is a tool error.

A run is recorded as a timeline under `target/spul/timelines`. With
`SPUL_TIMINGS=1` it also logs how long each cargo, npm, Python and Ruby command
took, as CI does. `SPUL_TIMINGS_FILE=<file>` keeps those times, and those of
each call a daemon answers with its browser round trips, as lines of JSON
(`crates/spul-build/src/timing.rs`), and `spul timings <file>` says from them
where the time went.
`spul test --affected` skips tests whose dependency hash has not changed
since they last passed. It runs tests that need no world before those that
drive an app in it, and skips those of the second kind, as `blocked`, that
depend on something whose tests failed among the first. `spul query <run>` prints a run's events.
`spul diverge <run>` compares a run with its baseline (`--baseline`, or
the last passing run of the same test at the nearest ancestor commit, or on
changed files) and prints the first event that differs, in one line. A run
records its commit only when no tracked file had changed, and otherwise the
one they changed from. The default baseline also needs the run to record its
test. `spec/diverge.md` has the rules. When Spul opens the repo (at most once an hour), it
prunes what divergence no longer needs and is over a day old: passes of a
test at a commit behind the last two, and blobs no remaining run names,
such as bodies a `timeline.diverge` reply stored to fit its budget.

`spul view` serves the live view of those runs (including runs still going)
at http://127.0.0.1:7778/; build it first with `npm run build -w liveview`.

With `SPUL_CHROMEDRIVER` set (see the browser tests), the daemon also runs
browser sessions in real Chrome over WebDriver BiDi, and
`SPUL_BIN=$PWD/target/debug/spul npm run e2e:spul -w e2e` runs the e2e
suite through it.

CI runs for a pull request against `trunk`. One on top of another waits its
turn, since GitHub runs only so many jobs at once: it is tested when it is
retargeted to `trunk` with `trunk` merged in, or when someone runs CI by hand
on its branch (`gh workflow run ci.yml --ref <branch>`). A run by hand leaves
out Windows, which would double it, as the run against `trunk` has what the
change needs there. Add `-f windows=true` for a change that is about Windows.
For a stack, run the top branch: it has the changes of all those below it.

A pull request that changes only files in `spec/` skips nearly all of it. If
it changes a schema or an example, one job runs the tests that read them; if
it changes only the Markdown, no tests run. The suites that drive a whole
app run once it is on `trunk`. Types that go with a schema change are
outside `spec/`, so a pull request that has them runs everything, and so
does every push to `trunk`.

Any other pull request runs the jobs that it can affect. `.github/plan` asks
Spul's build graph which tests each changed file feeds, and picks the jobs that
run them. A change to Spul itself or to `spul.toml` runs every job, and so does
a file that nothing is known of. A crate's or a probe's own test file runs only
its tests and the static checks. A skill in `skills/` runs the skills'
scenarios, the tests of the crates that ship it and the static checks. The
summary of the job "Build spul" says what each file affects. To see it for what
you have committed, before you push:

```sh
SPUL_BIN=$PWD/target/debug/spul node .github/plan/src/main.ts --base "$(git merge-base origin/trunk HEAD)"
```

Windows takes nearly half of the machine time, so there a change to shared code
runs a small check: the Rust tests of builds, services and the CLI for a change
to Spul, the part named `spul ci` for one to another package, with the part
named `probes` too for one to a probe, and `spul ci` and the CLI's tests for one
to a skill. A file with code for Windows runs all that it can affect, and one for
Unix alone runs nothing. CI goes by the file's name, such as `system_windows.rs`
or `system_unix.rs`, and else by what is in it, such as `cfg(windows)` or
`win32`.
So keep code for one platform in a file of its own.

What a pull request left out runs on `trunk`. When that fails, CI opens an issue
named "CI fails on trunk", with what merged since it last passed, and closes it
once `trunk` passes.

When a test or a job reads a file outside its own package, name the file in the
target's `inputs` in `spul.toml`, or add it to the rules in
`.github/plan/src/plan.ts`. Otherwise a pull request that changes the file skips
that test, which then first runs on `trunk`.

CI runs `spul ci` once on Chrome and once on Firefox, both on Linux, each
split with `--filter` into jobs that run side by side: the Rust tests, the
skills' scenarios, the checkout's tests, and everything else. The own tests of
the Node.js, Python and Ruby probes use no browser, so they run on Chrome's side
only. On Windows they are a job of their own.
`.github/plan/src/parts.ts` lists the parts. A job should take no more than ten
minutes, so split one that gets close. On Linux one job builds `spul` for the
others. Those that measure its speed take both sides of the comparison from
another (`.github/actions/speed-checkouts/sides.sh`), as one machine has to
build both. The first also hands out the debug build of Spul's crates
(`.github/actions/setup/built.sh`), which `spul ci` would else make in each.
A pull request plays each skill whole. The plays with a step cut out run only
each night on `trunk` (`.github/workflows/skills-replays.yml`): after a change
to a skill's steps, run them on your branch with
`gh workflow run skills-replays.yml --ref <branch>`.
`.github/workflows/mac-nightly.yml` runs `spul test --filter spul-act` in real
Chrome on a Mac, because typing selects a field's text with Command+A there. Mac
runners are scarce, so it runs only each night on `trunk`: after a change to
typing, run it on your branch with
`gh workflow run mac-nightly.yml --ref <branch>`.
`.github/workflows/windows.yml` runs `spul ci` on Windows too, split in much
the same way, in Chrome for the pull requests that can affect it and in Firefox
each night. The plays with a step cut out run only on Linux. Each night one test
starts Edge there: `gh workflow run windows.yml --ref <branch> -f browser=edge`.
`.github/workflows/starters.yml` makes a project with each framework's own
starter each night, and has Spul build and test it unchanged
([starters](starters/README.md)).
`.github/workflows/packages.yml` makes the npm packages people install Spul
from, and tries them on machines with no browser and none of this repository
([packaging](packaging/README.md)): on Linux and Windows for a pull request that
changes them, and on every system each night.
`.github/workflows/release.yml` sends them to npm, where a maintainer approves
them. Started without `stage`, it is a rehearsal and sends nothing
([Releasing](packaging/README.md#releasing)).
`.github/workflows/android.yml` tests the checkout's Android app
(`examples/checkout/android`) on the machine and in an emulator. A pull request
that changes the app or the tapes that answer it is tested on Android 16, the
most used version. `trunk` is tested on 17 too, after such a change and each
night. It runs Gradle, as Spul does not build Android apps yet.
`.github/workflows/shops.yml` gives each `examples/shop-<stack>` jobs of its
own, on Linux in both browsers and on Windows in Chrome, with Windows in
Firefox each night. It finds the shops by their directories, and keeps to the
targets with `shop-<stack>` in their names, which every package of a shop needs.
What a shop needs from the machine, such as Ruby or pnpm, it reads from the
shop's files (`.github/actions/setup-shop`). A Postgres is running for the
shop's own tests, with `PGHOST`, `PGUSER` and `PGPASSWORD` saying how to reach
it.
The table in [docs/frameworks.md](docs/frameworks.md) has to say what these jobs
tested. For a pull request each job fails when its own row does not, and says
which version or place it tested. On `trunk` the last job of a run checks the
whole table, and prints the one to put there. A new shop needs
an entry in `examples/shop/scripts/frameworks.ts` first.
Each night a shop with a patch in `examples/shop/previous` is also tested on an
earlier version of its framework, and `.github/workflows/shops-newest.yml`
tests every shop on the newest releases its manifest allows. When a change to a
shop makes `npm test -w examples/shop` say that a patch no longer fits, bring
the patch up to date with it.

### The website

`site/` is the source of Spul's website, a project of its own with
[Astro](https://astro.build/) and
[Starlight](https://starlight.astro.build/). It makes a page of each guide in
`docs/`, whose title is the guide's first heading and whose links lead to other
pages, or else to the file on GitHub. [site/README.md](site/README.md) says how
to run it.

`site/suite` tests the built site in a browser that Spul drives.

In CI it has a job for each browser. A pull request runs them when it changes
`site/`, `docs/` or what builds them, or when it moves or removes any file, as
a guide may link to it. Each push to `trunk` runs them too.

### Speed budgets

`budgets.toml` says how fast Spul has to be (`spec/performance.md`), and
`spul-bench` measures it:

```sh
cargo build --release -p spul -p spul-bench
./target/release/spul-bench measure                      # everything, minutes
./target/release/spul-bench measure tap-to-settled --on chrome
```

It edits files in this repository to time an edit, and puts them back. Keep
the machine quiet while it runs. `--out FILE` keeps the results. What it runs
here is recorded under `target/spul/timelines` with everything else; to measure
other code, or to keep yours apart, build it in a worktree and give that to
`--of DIR`. How each
budget is measured, and how a new adapter adds its sample project, is in
`crates/spul-bench/measures.toml`.

`spul-bench compare` judges a change as CI does: it measures your checkout
and its base in turn, and says which budgets the change breaks. The base
needs a checkout and a release build of its own. Keep the two alike: packages
installed in only one of them make it slower.

```sh
git worktree add ../spul-base "$(git merge-base HEAD origin/trunk)"
(cd ../spul-base && npm ci && cargo build --release -p spul)
./target/release/spul-bench compare --base ../spul-base tap-to-settled --on chrome
```

A time is `unclear` when the samples are too noisy to say which side of its
margin it is on. More samples are then taken, twice at most and for about two
minutes in a run, and judged with the first ones. If it is still unclear, that
is neither a pass nor a fail.

`spul-bench nightly` judges the files that `measure --out` wrote against the
limits. `spul-bench ci-job` adds how long a CI run's slowest Linux job took.

CI runs both: `compare` on a pull request, with its table in the job's
summary, and `nightly` on trunk, which keeps its results in `results.jsonl`
on the branch `performance-results`. A pull request that touches only what no
budget runs, such as docs or skills, is not compared: `ci.yml` lists those
paths. When you add a budget for a time, run
the "Speed budgets' noise" workflow on your branch to find the margin it can
bear: it compares a commit with itself 50 times.

### Spul on Spul, as you write

`spul watch` hashes the build graph every half second (`--interval MS`
changes that). When a hash moves, it sends the changed targets and their
dependents to the daemon as a build, then, if they built, runs the affected
tests. The first step builds everything. Each build and each test is a run
the daemon records, so it can be read back with `spul query <run>` while
you keep editing.

Keep one daemon up and point watch at it:

```sh
cargo build -p spul
cp -p target/debug/spul target/spul-daemon   # watch rebuilds target/debug/spul
export SPUL_BIN=$PWD/target/debug/spul    # the client's tests drive it
./target/spul-daemon up --listen 127.0.0.1:7777 &
./target/debug/spul watch --daemon ws://127.0.0.1:7777
```

The daemon keeps running the Spul it started with; the tests always use
the freshly built `target/debug/spul`. While the two are the same build
(`cp -p` keeps the file's time, which tells), the suites run on the daemon
itself and its warm browser. After a change to Spul they start the new one
for themselves, which is slower. To pick up changes to the daemon
itself, copy the binary again and restart the daemon, then watch: when its
daemon goes away, watch stops with exit code 3. Without `--daemon`, `spul watch` runs its own daemon
for as long as it runs. Runs are kept under `target/spul/timelines`.

A component's tests (`[components]` in `spul.toml`, see
`spec/components.md`) rerun when the component, its harness or its tests
change, and a component mounted in a session still open on the daemon is
remounted there with its props as soon as its harness page rebuilds.

A test that failed reruns on every change until it passes. A build that
fails, or that Spul could not run (a tool error), skips the tests until the
next edit. Stop watch with Ctrl-C.

### Every method from the command line

`spul <noun> <verb>` calls any protocol method: `spul session new`,
`spul tree get --session s-1 --max-bytes 4096`, `spul timeline diverge
--run r-1`. Each top-level param is an option with `_` read as `-`; text
params take the text, numbers and objects or arrays take JSON
(`--capabilities '["fork"]'`). `--json` prints the result, or the
protocol's error, as JSON on stdout, for agents and scripts; `--help`
lists a method's options from the schema. An error report lists the
values that would have worked (`choices`), the elements a locator matched
(`candidate`) and each next call as a command to run, with why. The short
commands (`spul test`, `spul build`, `spul diverge`, `spul gaps`) keep
their meaning when no verb follows, so `spul build run` is `build.run`, not
a build of a target named `run`.

### Spul for agents: `spul mcp`

`spul mcp` serves MCP on stdin and stdout, for an agent host to start as a
stdio server (command `spul`, args `["mcp"]`). It has one tool per protocol
method, named as spec/agents.md says (`session.new` is `session_new`), with
input and output schemas generated from `spec/protocol.schema.json`, so a
new method needs no change in `crates/spul-mcp`. Each call is forwarded to
the daemon `--daemon` names (without it, one it starts for itself), which
checks params and capabilities and cuts replies to `max_bytes`; an error
comes back whole as a tool error, with its next calls. What a reply cut is
the resource `spul://handle/<handle>`, read through `handle.read`. Each
skill in `skills/` is a prompt.
For the daemon it starts itself, `--capabilities` caps what any session may
be granted and `--record-tapes` records tapes, as for `spul up`; the daemons
that daemon's test scripts start inherit both (spec/agents.md,
"Capabilities").

### Skills for agents

`skills/` holds what Spul teaches the agents of a project that uses it, in
the form [spec/skills.md](spec/skills.md) fixes: a folder with a `SKILL.md`
for each skill, and the block for a project's AGENTS.md. They name methods
and params only through references, such as `{{tool session.fork}}`, which
`crates/spul-skills` checks against the schema and writes out. To see what is
wrong with one, by file and line:

```sh
cargo test -p spul-skills
cargo test -p spul skills    # the spul commands they name
```

`spul init` writes them into the repository it runs in, and `spul init
--check` says whether they are up to date.

Each night, Claude Code and Codex try them on the checkout, when the
repository lets them sign in. A red run stops no pull request:
[examples/checkout/skills/README.md](examples/checkout/skills/README.md) says
what it means and how to run it by hand.

This repository uses them too. After a change in `skills/`, write them out
again and commit the result with it; CI fails when they differ:

```sh
cargo build -p spul
./target/debug/spul init
```

`spul init` keeps a skill file that was edited by hand. Delete that file and
run it again to have Spul's back.

A new skill or subagent file is picked up by itself. Renaming a method or a
param fails these tests until the skills that use it follow, in the same pull
request.

### Browser tests

The browser tests drive a real headless browser over WebDriver BiDi:
Chrome by default, or Edge or Firefox with `SPUL_BROWSER=edge` or
`SPUL_BROWSER=firefox`.

- Chrome runs through chromedriver, whose major version must match
  Chrome's. The tests look for `chromedriver` on `PATH`, or take
  `SPUL_CHROMEDRIVER`, `SPUL_CHROME` and `SPUL_CHROME_ARGS` (for example
  `--no-sandbox` in a container).
- Edge (`SPUL_BROWSER=edge`) is the same with msedgedriver: `SPUL_EDGEDRIVER`,
  `SPUL_EDGE` and `SPUL_EDGE_ARGS`. CI runs one test in it, each night on
  Windows. spul-bench and rung 1 of `e2e` do not run in it.
- Firefox speaks BiDi itself, so Spul starts it directly with its BiDi
  server on. The tests look for `firefox` on `PATH`, or take
  `SPUL_FIREFOX` and `SPUL_FIREFOX_ARGS`. Clients that start their session
  over classic WebDriver HTTP (WebdriverIO, say) also need geckodriver:
  `geckodriver` on `PATH`, or `SPUL_GECKODRIVER`.

Where neither a variable nor `PATH` names one, `spul` itself asks Selenium
Manager, from the npm package `@selenium/manager` or at `SE_MANAGER_PATH`, which
finds or downloads the browser and its driver. The tests do not: they say
which browser they ran in, or skip. Where Linux blocks Chrome's
sandbox (for root, in many containers, and on newer Ubuntu for a Chrome that
is not a package), `spul` adds `--no-sandbox` itself and says so.

Without the browser they skip, except in CI, where `SPUL_REQUIRE_BROWSER=1`
makes them fail instead.
The WebdriverIO check also needs `npm ci --prefix crates/spul-browser/tests/wdio`.
The Angular pages are built with `npm ci --prefix crates/spul-build/tests/samples/angular`.

## Who owns what

| Path | Area |
| --- | --- |
| `spec/`, `crates/spul-protocol` | Contracts |
| `crates/spul-daemon`, `crates/spul`, `docs/errors` | Daemon, protocol server, CLI, and what each error code means |
| `crates/spul-timeline` | Timeline store and queries |
| `crates/spul-browser` | Browser driver and BiDi endpoint |
| `crates/spul-semantic`, `probe/web` (tree) | Semantic model for web |
| `crates/spul-act`, `probe/web` (idle) | Settling, actions, assertions |
| `crates/spul-build` | Build driver and hashed graph |
| `crates/spul-process` | Ending the processes Spul started, on Windows |
| `liveview`, `client/ts`, `e2e`, `testdata` | Live view, client, e2e suite |
| `crates/spul-engine`, `.github` | Integration: the wired engine and CI |
| `crates/spul-diverge` | First divergence |
| `crates/spul-world` | World control: the gated network and tapes (`gate`, `glob`, `host`, `tape`, `network`, `drift`, and `services` between services), and browser state and device (`context`, `cookies`, `device`, `snapshot`) |
| `examples/checkout` | Reference app: a cart service in Node.js, a pricing service in Python, Postgres, a job queue, a web client and an Android app |
| `examples/shop` | The end-to-end suite of a small shop that is written in every web framework Spul supports, and what each one has to do |
| `packaging` | The npm packages people install Spul from: `@spul/test`, and one for each system with the program, the probes and the live view |
| `starters` | Spul on a project fresh from each web framework's own starter command, each night |
| `examples/shop-<stack>`, `examples/shop/stacks/<stack>` | That shop in one framework, and what runs the suite on it |
| `probe/node`, `probe/python`, `probe/ruby`, `probe/conformance` | Service probes for Node.js, Python and Ruby, and their shared conformance suite |
| `crates/spul-service` | Services: starting them, warm reset, slices and template database clones |
| `crates/spul-gaps` | Changed code no test checks: corrupting functions in a copy of the repository |
| `crates/spul-bench`, `budgets.toml` | Speed: the budgets Spul keeps to, and what measures them |
| `crates/spul-mcp` | MCP server: one tool per protocol method |
| `site` | The website: its pages, how it looks and its tests. The guides it shows are in `docs/` |
| `skills`, `crates/spul-skills` | Agent skills: the skills, subagents and AGENTS.md block Spul ships, and what checks and writes them out |
| `.agents`, `.claude`, the block in `AGENTS.md` | Written by `spul init` from `skills`: change them there, then run it again |

Stubs answer with a `not_implemented` tool error until the crate that
owns them replaces them. A tool error is never a pass or a fail.
