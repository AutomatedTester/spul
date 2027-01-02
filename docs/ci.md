# Spul in CI

`spul ci` builds everything, then tests everything, and fails when either does.
This page has a GitHub Actions workflow that runs it, and says how to look at
a run that failed there. An agent can write the workflow for you: ask it to use the
skill `spul-set-up-ci`, which `npx spul init` puts in your project.

## A workflow to copy

Put this in `.github/workflows/spul.yml`. Commit your `package-lock.json`, and have
git ignore `target/spul/`, where Spul keeps its records:

```yaml
name: Spul
on:
  push:
    branches: [main]
  pull_request:
permissions:
  contents: read
jobs:
  spul:
    runs-on: ubuntu-latest
    timeout-minutes: 30
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0 # A failure is compared with a pass at an earlier commit
      - uses: actions/setup-node@v7
        with:
          node-version: 24
          cache: npm
      - run: npm ci
      - uses: actions/cache/restore@v6
        with:
          path: |
            target/spul/timelines/runs
            target/spul/timelines/blobs
          key: spul-${{ github.sha }}
          restore-keys: spul-
      - run: npx spul ci
        env:
          SPUL_LOG_DIR: ${{ github.workspace }}/target/spul/logs
      - if: failure() || cancelled()
        uses: actions/upload-artifact@v7
        with:
          name: spul-recording
          path: |
            target/spul/timelines
            target/spul/logs
          retention-days: 14
      - if: github.event_name == 'push'
        run: find target/spul/timelines/runs -mindepth 1 -maxdepth 1 -mtime +7 -exec rm -r {} +
      - if: github.event_name == 'push'
        uses: actions/cache/save@v6
        with:
          path: |
            target/spul/timelines/runs
            target/spul/timelines/blobs
          key: spul-${{ github.sha }}
```

If your main branch has another name, change it in `branches`. If your
`package.json` is not at the root of the repository, see
[below](#what-your-project-may-need-as-well).

It does three things beyond running the tests:

- **It keeps the runs that passed on your main branch.** A test that fails is
  compared with its last pass at the nearest earlier commit, and its line in
  the log names the first thing that differs. That needs the earlier commits
  too, which `fetch-depth: 0` gets: without it, there is nothing to
  compare with. Nor is there before the workflow has passed once on your main
  branch, or when it has not run for a week. The log then says that there is no
  accepted baseline. Runs older than a week are dropped, so that the cache does
  not keep growing.
- **It keeps the recording when something fails** or runs out of time, for 14
  days.
- **It keeps what your build and test commands printed**, beside the
  recording.

A pull request from a fork works too, as the workflow uses no secrets.

## When it fails

The end of the log has a line for each test:

```text
fail       app::a tap adds one: nothing matches {"role":"button","name":"Count is 1"}; first divergence from r-1a2c2c23c3dp72d6-4 in run r-1a2c2c2653ap7889-4: event 19 (tree): tree.children[4].name is "Count is 2"; the baseline r-1a2c2c23c3dp72d6-4 had "Count is 1" at event 19
```

Often that is enough. To see each step of the run, open the recording on your
machine, in your project. `<id>` is the number after `/runs/` in the address of
the workflow's run, and `gh` is [GitHub's command line](https://cli.github.com):

```sh
gh run download <id> --name spul-recording --dir spul-recording
mkdir -p target/spul
cp -R spul-recording/. target/spul/
rm -r spul-recording
npx spul view
```

Open the address it prints, and choose the run that the line names. It has the
page, the network and what each service did at every step. The run it was
compared with is there as well.

| `spul ci` exits with | It means |
| --- | --- |
| 0 | What ran passed |
| 1 | The build or a test failed |
| 2 | The command was wrong, such as an option that does not exist |
| 3 | Spul could not tell, such as when a service did not start. It is not a failure of your app |

**A recording has what your app showed and sent**, such as names, form fields
and answers from services. With saved snapshots it has cookies and what the
browser stored too, and so perhaps a session that is signed in. Anyone who
can read a repository on GitHub can download it. So test with made-up data and
accounts, and leave out what must not be kept with
[`redact`](../spec/world.md) in `spul.toml`.

`redact` takes out headers, query parameters and the fields of what is sent and
answered. It does not take out what a page shows, what is in a file that the
page downloads, or what a test types, which a recording keeps so that the run
can be forked. A fork and a promoted test send `spul:redacted` in place of what
was taken out.

## What your project may need as well

| Your project has | Add |
| --- | --- |
| pnpm | `pnpm/action-setup` before `actions/setup-node`, which needs it for `cache: pnpm`. Then `pnpm install --frozen-lockfile` and `pnpm exec spul ci` in place of `npm ci` and `npx spul ci` |
| Yarn | `cache: yarn`, and `yarn install --immutable` and `yarn spul ci` (Yarn 1: `--frozen-lockfile`). For a newer Yarn than 1, a step with `corepack enable` before `actions/setup-node` |
| `package.json` in a directory such as `web/` only | `npm ci --prefix web`, `cache-dependency-path: web/package-lock.json` for `actions/setup-node`, and `./web/node_modules/.bin/spul ci`, run at the root |
| Python | `actions/setup-python` with your version. `spul ci` makes each project's `.venv` and installs what it needs. With a `uv.lock`, also `pipx install uv` |
| Ruby | `ruby/setup-ruby` with your version. `spul ci` runs `bundle install` |
| Postgres in `[databases]` of `spul.toml` | Nothing on `ubuntu-latest`, which has Postgres. Spul starts one of its own for the tests |
| Redis in `[databases]` | `sudo apt-get update && sudo apt-get install -y redis-server` as a step. Spul starts one of its own from it |
| Tests that use a database you start yourself | A [service container](https://docs.github.com/en/actions/tutorials/use-containerized-services), with its address in the step's `env` |
| A variable the app cannot start without | A made-up value in the service's `env` in `spul.toml`, not a secret |
| Tapes | Nothing: commit them. CI replays them and never records |

Unless it says otherwise, put each step just before `npx spul ci`. A browser needs no step: the runner has
Chrome, and Spul gets one where there is none.

To see that the workflow will work before you push it, run its commands in a
new clone. That has only what you committed, as CI does:

```sh
git clone . /tmp/clone
cd /tmp/clone
npm ci
npx spul ci
```

## Sharing the work between machines

`--shard 1/4` builds everything and runs a quarter of the tests. Give each of four
machines its own quarter:

```yaml
    strategy:
      fail-fast: false
      matrix:
        part: [1, 2, 3, 4]
```

Then run `npx spul ci --shard ${{ matrix.part }}/4`, and put `${{ matrix.part }}` in the
name of the recording and in each cache key, after `spul-`:
`spul-${{ matrix.part }}-${{ github.sha }}`, and `spul-${{ matrix.part }}-` in
`restore-keys`.

- The test files that Node.js's own runner, Vitest and Jest run are shared out one
  by one. The tests in one file stay together.
- The tests of a component stay together, and so do those of a Python, Ruby or Rust
  project: one machine runs them all.
- A `test` script that starts another runner is run whole by each machine, as Spul
  cannot share it out.
- A machine that gets no tests passes, and says `none of the tests to run are in this
  part`. With `--name` it says which name no test of its part has. When every machine
  says so, look for a typing mistake.
- `--last-failed` is not shared out: each machine runs all the tests that failed on it.

Before you add machines, see whether one is used well: [`--workers`](adopting.md#tests-run-side-by-side)
says how many test files it runs at once.

To choose yourself what each machine does, use `--filter`. It builds and tests only
the targets whose id has a text in it, such as `npm:@acme/shop`. The first lines that
`spul ci` prints, of the build, have the ids. Let one machine take the rest, so that a
package you add later is tested as well:

```yaml
        include:
          - { part: shop, filter: "npm:@acme/shop" }
          - { part: rest, filter: "!npm:@acme/shop" }
```

The step is then `npx spul ci --filter "${{ matrix.filter }}"`.

The same works for a second browser, with `SPUL_BROWSER: ${{ matrix.browser }}` in
the step's `env`. A run in one browser is only compared with runs in the same one.

`--filter` picks packages, and not tests. To run a test that failed in CI on your
own machine, copy its name: `npx spul test --name "my-app::a tap adds one"`. See
[Run one test](first-test.md#run-one-test).

## Other CI systems

They need the same four things: the whole git history, `npm ci`, `npx spul ci`,
and `target/spul/timelines` kept from passing runs of your main branch and
from runs that fail.
