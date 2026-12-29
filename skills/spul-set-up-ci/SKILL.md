---
name: spul-set-up-ci
description: Write a GitHub Actions workflow that builds and tests a project with Spul, and show that it passes and that it fails when the app breaks. Use when a person asks to run Spul in CI, or when a Spul workflow lacks what the project now needs.
---
# Run Spul in CI

`{{command ci}}` builds everything, then tests everything. The workflow around it
installs what the project needs, keeps passing runs to compare a failure with,
and keeps the recording of a run that failed.

## Steps

1. **Read what the project needs.** Look at `spul.toml`, the lockfiles, the
   files that name versions (`.nvmrc`, `.python-version`, `.ruby-version`,
   `engines`) and the workflows in `.github/workflows`. If one runs Spul already,
   change that one. If one runs the same tests without Spul, leave it and tell
   the person. For another CI system, do the same steps there.

2. **See that it passes here.** `{{call build.run}}`, then
   `{{call test.run {"selection": "all"}}}`. Read every item, as
   {{skill spul-run-tests}} says. Do not go on to CI with a test that fails or
   that Spul could not tell: put that right first, or report it.

3. **Write the workflow**, as `.github/workflows/spul.yml`. Name the
   project's main branch in `branches`, and its Node.js version, 22.18 or newer:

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
             path: target/spul/timelines
             key: spul-${{literal {{ github.sha }} }}
             restore-keys: spul-
         - run: npx spul ci
           env:
             SPUL_LOG_DIR: ${{literal {{ github.workspace }} }}/target/spul/logs
         - if: failure()
           uses: actions/upload-artifact@v7
           with:
             name: spul-recording
             path: |
               target/spul/timelines
               target/spul/logs
             retention-days: 14
         - if: github.event_name == 'push'
           run: find target/spul/timelines/runs -mindepth 1 -maxdepth 1 -mtime +14 -exec rm -r {} +
         - if: github.event_name == 'push'
           uses: actions/cache/save@v6
           with:
             path: target/spul/timelines
             key: spul-${{literal {{ github.sha }} }}
   ```

   Add what the table below says, before `npx {{command ci}}`.

4. **Try it in a new clone.** Commit the workflow on a branch, clone the
   repository into a temporary directory, and run each `{{literal run}}` line of the
   steps there, up to `npx {{command ci}}`, without the variables that only this
   machine has. A clone has only what is committed. When a test fails there and
   not here, a file it needs is often one git ignores, such as a tape or a
   `.env`: `git status --ignored` lists them, and
   `{{command query <run> --stream network}}` in the clone shows each request that
   nothing answered as `refused`. Commit the file, or put a made-up value in the service's `env` in
   `spul.toml`. Never commit a secret. Then try a new clone, until it exits with
   0 and Spul could tell for every item.

5. **Break the app in the clone.** Change something there that a test looks
   for, commit it, and run `npx {{command ci}}` again. It must exit with 1, and the test's line
   must have a "first divergence". If it says there is no accepted baseline, the
   history or the earlier runs are missing. Then delete the clone.

6. **Hand it over.** Pushing and opening a pull request is the person's to
   ask for. If they did, read the run on GitHub too: `gh run watch`, then
   `gh run view --log`. If not, say that it has not run on GitHub yet.

## What a project may need as well

| It has | Add |
| --- | --- |
| pnpm or Yarn | Its setup action, `cache` with its name, and its own commands: `pnpm install --frozen-lockfile`, `pnpm exec {{command ci}}` |
| Python | `actions/setup-python` with its version. Spul makes each `.venv` and installs into it. `uv.lock`: `pipx install uv` |
| Ruby | `ruby/setup-ruby` with its version. Spul runs `bundle install` |
| Postgres in `[databases]` | Nothing on `ubuntu-latest`: Spul starts its own from the one installed there |
| `engine = "redis"` in `[databases]` | `sudo apt-get update && sudo apt-get install -y redis-server` |
| Tests that need a server Spul does not start | A service container, with its address in `env` |
| Tapes | Nothing. They are committed, and CI replays them |
| Tests in Firefox | `SPUL_BROWSER: firefox` in `env`, and the browser's name in the cache keys |

A browser needs no step.

## Reading a failure in CI

A test's line in the log has its first divergence. To see more, download the
recording in the project, copy it in and open the live view:

```sh
gh run download <id> --name spul-recording --dir spul-recording
mkdir -p target/spul && cp -R spul-recording/. target/spul/ && rm -r spul-recording
```

Then `{{command view}}`, or {{skill spul-read-divergence}} with the run its
line names. Exit code 3 means that Spul could not tell, which is no failure of the app.

## Never

- Hide a failure: no `continue-on-error`, no `|| true`, no pipe that loses the
  exit code, and no step that runs the tests again.
- Leave out `fetch-depth: 0`. Without the history a failure has no baseline.
- Record tapes in CI, or put a secret in the workflow. A recording holds what
  the app showed and sent, and all who can read the repository can download it.
- Use `pull_request_target`: it gives a stranger's code the repository's rights.
- Remove or change another workflow without asking.

## Done when

The new clone passes, and fails with a first divergence once the app is broken.
Tell the person what the workflow does, and what you added for this project.
