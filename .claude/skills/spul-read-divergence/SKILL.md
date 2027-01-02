---
# spul:generated sha256:ae9ac230672ea0e4ac246b7ffbf6862f4c967a6e6951fb47b5a190d7caf895c5
name: spul-read-divergence
description: "Finds the cause of a red test, or of a run that changed on the same inputs, from the first event that differs. Use when a test fails under Spul, or passes with a note about nondeterminism, before changing any code."
license: Apache-2.0
---

# Read a first divergence

Spul keeps a timeline of every test's run. When one goes wrong, it compares
the run with the last one that passed and gives the first event that differs,
with what caused it. That is the bug report. Start there, not from the
assertion that failed, which is often far from the cause.

## Steps

1. **Find the run.** For a test that failed, the
   `items.details.run` of its item, with
   `items.details.at` the line that failed. For one that
   passed with a reason, `items.reason` names it:
   `first divergence from <baseline> in run <run>`. Without a result yet,
   `spul test run --selection affected --json`. When an item names no run,
   the test has no timeline, as a unit test or a build has none: the reason is
   the failure, so work from that and leave the steps below.
2. **Find what to compare it with.** The reason names the baseline, and
   `items.details.changed.baseline` has it for a test that
   failed: the last run that passed. Without one, the test has not passed on
   this code before. For a test that passed before your change, make a baseline: undo the
   change (or check out the commit before it),
   `spul test run --filter <target> --selection all --json`, put the
   change back, `spul test run --selection affected --json`, and take the run
   and the baseline it names.

   If the test is new, look at `items.details.candidates`
   first: what is closest on the page to the element it did not find. Then
   read the run itself, as in step 5, and say that you had nothing to compare
   it with.
3. **Ask where they part.**
   `spul timeline diverge --baseline <baseline> --run <run> --json`.
   - `first.line` says it in one line.
   - `first.kind` is
     `changed`,
     `missing` (only the baseline has
     the event) or `extra` (only this
     run has it). A change from one sort of event to another, such as from a
     request to a change of the screen, is a missing event too: the app did
     the second because it never did the first.
   - `same_inputs` decides what you look for. When
     it is false, look for the change that did this. (It is false too when
     Spul does not know the inputs of one of the runs.) When it is true, no
     change did: the app depends on something it did not declare, such as
     random bytes, the real time or the order of a race.
   - An `outcome` of
     `same` means that the app did what it
     did before, so the test's own expectation has changed.
4. **Go to the deepest cause.** `first.causes` runs
   from the nearest cause to the deepest. If the reply has
   `handles` the chain was cut: ask again with a
   larger `--max-bytes`. Take the last one: its
   `first.causes.process` is where to look, and its
   `first.causes.line` what differs there. The same
   call can be listed more than once, for each time it was made. Without
   causes, the first difference is the cause, in
   `first.process`.
5. **Look at what led to it.** Read a few events before that cause's
   `first.causes.seq`:
   `spul timeline query --from-seq <from> --run <run> --to-seq <to> --json`.
   They name the request, query or job the code was in. What is missing from
   this run is in the baseline: query `baseline`
   around `first.causes.baseline_seq`, or around
   `first.counterpart.seq` when there are no
   causes. To see the screen
   before, read `first.frames.before.handle` with
   `spul handle read`; the frame after it has one too.
6. **Fix the cause.** Change the code of that process, at that request or
   query, not the place where it showed. When the inputs were the same, take
   the dependency away, or use a source that Spul controls: the language's
   ordinary clock and random numbers, not the operating system's random
   bytes.
7. **Try the fix from there.** A fork replays the test up to a point against
   the app as it is built now, in seconds. `spul build run --json` first, then
   `spul session fork --run <run> --seq <seq> --json` with the first
   difference's `first.event.seq`, or
   `first.frames.before.seq` when the event is
   missing. It stops just before the action the difference came from. Do that
   action: `spul act perform`, `spul app open` when it was the page's
   first load, or `spul http send` in a test without a browser. Check what
   the test expects with `spul assert state`, and end it with
   `spul session end`. Skip this when the inputs were the same: one good run
   shows nothing there.
8. **Run the tests again.** `spul test run --selection affected --json`. When
   the inputs were the same, commit the fix if you may, and
   `spul test run --filter <target> --selection all --json` twice: only
   the second has a run to be compared with. It must pass with no reason
   beside it. A race can hide for longer, so run it a few times more.

A fork is a session, so it needs one daemon for all its commands:
spul-run-tests says how to keep one.

## What good looks like

You can say, in one sentence, which process did what differently, and why
that made the test fail. The fix is there, the test passes, and its
expectation is as it was.

If the change was meant, the new behaviour is right and the test is out of
date. Say so, with the line, and change the test only then.

## Never

- Run the test again without a change to see whether it passes. On the same
  inputs a change is a finding.
- Change an expected value, a tape or a snapshot to make the test pass
  without knowing the cause.
- Add a sleep, a wait or a retry. Nothing was too slow: Spul acts once the
  app has settled.
- Stop at the first event when it has causes.
- Take a tool error for a divergence. Spul could not tell, so there is
  nothing to compare.
