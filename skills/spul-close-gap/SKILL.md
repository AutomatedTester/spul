---
name: spul-close-gap
description: Find what a code change leaves untested with Spul, and turn each gap into a test that fails when the code is broken. Use after changing an app's code, before calling the change done.
---

# Close a gap

A gap is something a change added that no test checks, such as a new button.
It is closed when a test passes on the change and fails once the code behind it
is broken. A test that only touches the code hides it.

{{only cli}}
A session lives in a daemon, and a command without `--daemon` starts one that
ends with it. So first run `{{command up --listen 127.0.0.1:0}}` in the
background, add `--daemon` with the address it prints to every command below,
and stop it at the end.

{{end}}
## Steps

1. **Run what the change reaches.** Spul reads gaps from the runs of the code
   as it is now, so build and test it first:

   ```sh
   {{call build.run}}
   {{call test.run {"selection": "affected"}}}
   ```

   If a test fails, stop and use {{skill spul-read-divergence}}. A
   `{{value test.run items.outcome tool_error}}` has not run: fix why, and test again.

2. **List the gaps.** Give the branch or commit the change started from:

   ```sh
   {{call graph.gaps {"base": "<base>"}}}
   ```

   Keep `{{field graph.gaps base}}` and each finding's `{{field GapFinding id}}`.
   If `{{field graph.gaps handles}}` is not empty, read the rest of the lists with
   `{{tool handle.read}}`. Then, by list:

   - `{{value GapList run}}`: unless the line says `no failures on this code`,
     make its `{{field GapFinding next}}` call and list again.
   - `{{value GapList blocked}}`: fix the failure it names, and list again.
   - `{{value GapList unexercised}}`: take each through the steps below. If a
     line says something is not known or cannot be told, make its
     `{{field GapFinding next}}` call once, and report it if that settles nothing.

3. **Start where it is on screen.** Make the finding's first
   `{{field GapFinding next}}` call, exactly as given. `{{tool session.fork}}`
   replays a test up to where the element shows. `{{tool session.new}}` opens
   nothing: `{{tool app.open}}` the URL its test opens, and take that test's
   actions first with `{{tool act.perform}}`. Then look:

   ```sh
   {{call tree.get {"session": "<session>"}}}
   ```

4. **Use it as a person would.** Find it by role and name, and where two match
   add the element around it as `{{param act.perform locator.within}}`:

   ```sh
   {{call act.perform {"session": "<session>", "intent": "tap", "locator": {"role": "button", "name": "Empty cart"}}}}
   ```

5. **Assert what it is for.** Work out what should happen from the change's
   purpose, not from what the last reply's `{{field act.perform diff}}` shows:

   ```sh
   {{call assert.state {"session": "<session>", "locator": {"role": "text", "name": "Your cart is empty."}, "expect": {"visible": true}}}}
   ```

   `{{tool assert.history}}` checks how often a request was sent. On a failure:

   - this test's tape lacks the request. Either the
     `{{field assert.state detail}}` says nothing in [world] answers it, or
     `{{call timeline.query {"run": "<run>", "streams": ["network"]}}}` has
     `differs` on it: the tape gave the answer to another body.
     `{{tool session.end}}`, then `{{tool session.new}}` as another of the
     finding's `{{field GapFinding tests}}`, one that sends the same request and
     body. In it, `{{tool app.open}}` and `{{tool act.perform}}` as that test
     does, then use the element and assert again. If no test sends it, write the
     test file by hand, as step 6 would, and have its tape recorded with
     {{skill spul-refresh-tapes}}, or report the gap as open.
   - else the app is wrong: you found a bug. End the session, fix the app and go
     back to step 1. Never change the assertion to match the bug.

6. **Promote it to a test.** Name what a person would see happen. The world's
   overrides in `spul.toml` go by test name, so begin it as the test you
   started from begins, such as `client: `. Then end the session:

   ```sh
   {{call session.promote {"session": "<session>", "name": "client: emptying the cart takes every line away", "language": "typescript"}}}
   {{call session.end {"session": "<session>"}}}
   ```

   The reply's `{{field session.promote code}}` holds only the assertions that
   passed: check that yours is there. Keep the files at
   `{{field session.promote path}}` and `{{field session.promote tape}}`. If it
   is refused, for a snapshot or a request the tape lacks, end the session and
   start again with `{{tool session.new}}` as a test without that problem.

7. **See it fail.** Break the code the test is about: make the function do
   nothing, or return the wrong thing. Then `{{tool build.run}}` and
   `{{tool test.run}}` as in step 1. In `{{field test.run items}}`, find the
   test that promoting gave you as `{{field session.promote test}}`:

   - `{{value test.run items.outcome fail}}`: it checks the change. Go on.
   - `{{value test.run items.outcome pass}}`: it does not. Put the code back,
     delete the test and its tape, and go back to step 3 to assert more.
   - `{{value test.run items.outcome skipped}}`, blocked by another failure: run
     it with `{{value test.run selection all}}` and its package as the
     `{{param test.run filter}}`.
   - missing: the package's test script does not look where it is. Promote it
     again with a `{{param session.promote path}}` that the script runs.

   If you cannot edit files, say this was not checked.

8. **Check that the gap is gone.** Put the code back, `{{tool build.run}}` and
   `{{tool test.run}}` once more, then `{{tool graph.gaps}}` with the
   `{{param graph.gaps base}}` you kept. The new test must be
   `{{value test.run items.outcome pass}}` and the finding's id must be gone.

## Changed code no test would notice breaking

`{{value GapList unverified}}` is in the reply only when asked for by name.
**Ask for it only when a person asked you to.** Spul then breaks each changed
function in a copy of the repository and runs its tests, with the daemon's
environment and the databases and services the tests always use. What it breaks
may be the check that stops a test from deleting something. To use others, see
https://github.com/AutomatedTester/spul/blob/trunk/docs/adopting.md.

```sh
{{call graph.gaps {"base": "<base>", "lists": ["unverified"]}}}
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
- Never count a tool error, `{{value ErrorKind capability_denied}}` included, as
  a pass or a fail. Report it.
