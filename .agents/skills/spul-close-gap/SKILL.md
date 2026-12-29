---
# spul:generated sha256:0ed39a0d12e94b8fc0a7e8144188bb3df81cca31fb09cd8e434ae3ed4db088fa
name: spul-close-gap
description: "Find what a code change leaves untested with Spul, and turn each gap into a test that fails when the code is broken. Use after changing an app's code, before calling the change done."
license: Apache-2.0
---

# Close a gap

A gap is something a change added that no test checks, such as a new button.
It is closed when a test passes on the change and fails once the code behind it
is broken. A test that only touches the code hides it.

A session lives in a daemon, and a command without `--daemon` starts one that
ends with it. So first run `spul up --listen 127.0.0.1:0` in the
background, add `--daemon` with the address it prints to every command below,
and stop it at the end.

## Steps

1. **Run what the change reaches.** Spul reads gaps from the runs of the code
   as it is now, so build and test it first:

   ```sh
   spul build run --json
   spul test run --selection affected --json
   ```

   If a test fails, stop and use spul-read-divergence. If one is
   skipped for a tool error, it has not run: fix the cause and test again.

2. **List the gaps.** Give the branch or commit the change started from:

   ```sh
   spul graph gaps --base <base> --json
   ```

   Keep `base` and each finding's `id`.
   If `handles` is not empty, read the rest of the lists with
   `spul handle read`. Then, by list:

   - `run`: unless the line says `no failures on this code`,
     make its `next` call and list again.
   - `blocked`: fix the failure it names, and list again.
   - `unexercised`: take each through the steps below. If a
     line says something is not known or cannot be told, make its
     `next` call once, and report it if that settles nothing.

3. **Start where it is on screen.** Make the finding's first
   `next` call, exactly as given. `spul session fork`
   replays a test up to where the element shows. `spul session new` opens
   nothing: `spul app open` the URL its test opens, and take that test's
   actions first with `spul act perform`. Then look:

   ```sh
   spul tree get --session <session> --json
   ```

4. **Use it as a person would.** Find it by role and name, and where two match
   add the element around it as `locator.within`:

   ```sh
   spul act perform --intent tap --locator '{"name":"Empty cart","role":"button"}' --session <session> --json
   ```

5. **Assert what it is for.** Work out what should happen from the change's
   purpose, not from what the last reply's `diff` shows:

   ```sh
   spul assert state --expect '{"visible":true}' --locator '{"name":"Your cart is empty.","role":"text"}' --session <session> --json
   ```

   `spul assert history` checks how often a request was sent. On a failure:

   - this test's tape lacks the request. Either the
     `detail` says nothing in [world] answers it, or
     `spul timeline query --run <run> --streams '["network"]' --json` has
     `differs` on it: the tape gave the answer to another body.
     `spul session end`, then `spul session new` as another of the
     finding's `tests`, one that sends the same request and
     body. In it, `spul app open` and `spul act perform` as that test
     does, then use the element and assert again. If no test sends it, write the
     test file by hand, as step 6 would, and have its tape recorded with
     spul-refresh-tapes, or report the gap as open.
   - else the app is wrong: you found a bug. End the session, fix the app and go
     back to step 1. Never change the assertion to match the bug.

6. **Promote it to a test.** Name what a person would see happen. The world's
   overrides in `spul.toml` go by test name, so begin it as the test you
   started from begins, such as `client: `. Then end the session:

   ```sh
   spul session promote --language typescript --name 'client: emptying the cart takes every line away' --session <session> --json
   spul session end --session <session> --json
   ```

   The reply's `code` holds only the assertions that
   passed: check that yours is there. Keep the files at
   `path` and `tape`. If it
   is refused, for a snapshot or a request the tape lacks, end the session and
   start again with `spul session new` as a test without that problem.

7. **See it fail.** Break the code the test is about: make the function do
   nothing, or return the wrong thing. Then `spul build run` and
   `spul test run` as in step 1. In `items`, find the
   test that promoting gave you as `test`:

   - `fail`: it checks the change. Go on.
   - `pass`: it does not. Put the code back,
     delete the test and its tape, and go back to step 3 to assert more.
   - `skipped`, blocked by another failure: run
     it with `all` and its package as the
     `--filter`.
   - missing: the package's test script does not look where it is. Promote it
     again with a `--path` that the script runs.

   If you cannot edit files, say this was not checked.

8. **Check that the gap is gone.** Put the code back, `spul build run` and
   `spul test run` once more, then `spul graph gaps` with the
   `--base` you kept. The new test must be
   `pass` and the finding's id must be gone.

## Changed code no test would notice breaking

`unverified` is in the reply only when asked for by name.
**Ask for it only when a person asked you to.** Spul then breaks each changed
function in a copy of the repository and runs its tests, with the daemon's
environment and the databases and services the tests always use. What it breaks
may be the check that stops a test from deleting something. To use others, see
https://github.com/AutomatedTester/spul/blob/trunk/docs/adopting.md.

```sh
spul graph gaps --base <base> --lists '["unverified"]' --json
```

Test what each function it names is for: by steps 3 to 6 if that shows on
screen, else with a unit test. Then do steps 7 and 8. Where it says something
is not known, step 7 is how to tell.

## Never

- Never take a pass as proof that a request's body was right, unless the test's
  world has `tapes.requests = "fail"`. Else a wrong body is only noted.
- Never promote a session with no assertion of what the change does, nor edit a
  promoted test until it passes.
- Never use CSS, XPath, test ids, sleeps, waits or retries. Every call answers
  once the app has settled.
- Never count a tool error, `capability_denied` included, as
  a pass or a fail. Report it.
