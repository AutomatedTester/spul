---
# spul:generated sha256:0edb192e761fb24a4ed3c08eeb70d819baa074c2ed089085d4b4c1eef8b2d5c6
name: spul-refresh-tapes
description: "Record the tapes that answer a test's network requests, for the first time or again. Use when a request was refused because no tape holds it, when a run says a tape is stale, or when a test is new and has no tape. Recording reaches real services, so a person has to have asked for it."
license: Apache-2.0
---

# Record or refresh a tape

In a gated world every request of a test is answered by a fixture or by the
test's tape: a file of what the real services answered once, kept in the
`tapes/` directory of the test's package. A request that neither holds is
refused, and the test fails naming it. That is a failure of the test, not of
Spul.

A tape is evidence, so it is only ever recorded. Recording calls the real
services: those Spul starts, and the real network for any other host. That
includes requests that change something, such as an order or an email.

## Steps

1. **Find what no tape answers.** A failed test's
   `items.reason` names its run. Read its network events:

   ```text
   spul timeline query --run <run> --streams '["network"]' --json
   ```

   Each event whose phase is `refused` names a method and a URL. For each,
   decide which it is before you record anything:

   - The app should not send it: a typo in the URL, a call made twice, a
     dependency nobody meant to add. Fix the app. The tape was right.
   - The change means to send it, or the test is new: it needs recording.
   - It is always the same and not what is under test, such as a script or
     an image: a fixture in `[world.fixtures]` in `spul.toml` is better.

   A run that says `tape <file> is stale` may have no refused request. The
   code that answered has changed since, and the test still replays the old
   answers. It is worth recording again if the change can alter an answer.

   A run says so in `nondeterminism`, in
   `target/spul/timelines/runs/<run>/run.json`.

2. **Get a person's word.** Recording runs every test of a package, not one,
   and of each package whose name contains the text you give. So all of
   their requests are sent for real. Unless a person asked for exactly that,
   stop and ask. Name the packages, each host outside `[services]` that will
   be called, and each request that is not a `GET`: those on the packages'
   tapes now, and those that were refused. Say that a refused request can
   hide later ones.

3. **Record.** First check that `git status` shows no change under the
   packages' `tapes/`: recording writes over them. Stop if it does. A daemon
   records when it was started to, and a session cannot turn it on. Name the
   package that owns the test, such as `npm:@acme/shop`:

   ```sh
   SPUL_RECORD_TAPES=1 spul test run --filter <package> --selection all --json
   ```

   Use `all`, since
   `affected` skips a package that has not
   changed. The suite needs what it always needs, such as a database.

   A test whose services Spul can start names their slice in its
   `[[world.overrides]]`, so that they answer and not the real network:
   `slice`, or `tapes = { slice = "<slice>" }` for a test of the client
   alone. `capability_denied` naming
   `record` means that you may not record here: report it.

4. **Read what was recorded.** A tape can be written even where its test then
   failed, so look before you trust it:

   - Every item is `pass`, or
     `skipped` for a test that has no tape. If
     one is not, find out why before you keep its tape.
   - Every run it made ended well. In `target/spul/timelines/runs`, each
     new `run.json` names its `test`, and its `outcome` is
     `pass`. For any other, the run's log says what went wrong, such as an
     answer that did not make it onto the tape:

     ```text
     spul timeline query --run <run> --streams '["log"]' --json
     ```

   - Which tapes changed. Put back each one nobody asked for: `git restore`
     one that was committed, and delete one this recording made. If you
     cannot, list them for the person.
   - Each changed status or body follows from a change in the code. One that
     does not is a bug the recording found: report it, and do not keep the
     tape.
   - No password, token, cookie or personal data is in it. Spul writes what
     it saw, whatever `[world.redact]` says. If there is any, do not commit
     the tape. Tell the person.

5. **Replay it.** Run the same tests from their tapes, on a Spul that does
   not record.

   ```sh
   spul test run --filter <package> --selection all --json
   ```

   Every item must be `pass`. If a request is
   refused now, the app asks for something else each time, such as a URL with
   the time in it. Look in `[world]` for a real clock, and on the run's
   `clock` stream for an `escaped` event. Do not record until it happens to
   pass.

6. **Hand it over for review.** Commit the tape with the change that needed
   it. An answer from a service is `provisional` until a person has read it.
   Leave it so: only they set `"status": "accepted"` and `accepted_by`. In
   your report give each tape, what changed on it and why.

## Never

- Write or edit a tape by hand, its `status` included.
- Set `network = "open"`, or add a host to `pass_through`, to
  get past a refused request. The test would then depend on the real service.
- Record because a test is red. If the app broke, the new tape makes the
  failure the expected answer.
- Hand over tapes nobody asked for. Nobody can review a change to all of
  them.

## Done when

The tests pass from their tapes with nothing refused, the only changed tapes
are the ones asked for, no `status` was edited by hand, and the person knows
what changed on each.
