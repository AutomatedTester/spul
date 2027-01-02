---
name: spul-read-divergence
description: Finds the cause of a red test, or of a run that changed on the same inputs, from the first event that differs. Use when a test fails under Spul, or passes with a note about nondeterminism, before changing any code.
---
# Read a first divergence

Spul keeps a timeline of every test's run. When one goes wrong, it compares
the run with the last one that passed and gives the first event that differs,
with what caused it. That is the bug report. Start there, not from the
assertion that failed, which is often far from the cause.

## Steps

1. **Find the run.** For a test that failed, the
   `{{field test.run items.details.run}}` of its item, with
   `{{field test.run items.details.at}}` the line that failed. For one that
   passed with a reason, `{{field test.run items.reason}}` names it:
   `first divergence from <baseline> in run <run>`. Without a result yet,
   `{{call test.run {"selection": "affected"}}}`. When an item names no run,
   the test has no timeline, as a unit test or a build has none: the reason is
   the failure, so work from that and leave the steps below.
2. **Find what to compare it with.** The reason names the baseline, and
   `{{field test.run items.details.changed.baseline}}` has it for a test that
   failed: the last run that passed. Without one, the test has not passed on
   this code before. For a test that passed before your change, make a baseline: undo the
   change (or check out the commit before it),
   `{{call test.run {"selection": "all", "filter": "<target>"}}}`, put the
   change back, `{{call test.run {"selection": "affected"}}}`, and take the run
   and the baseline it names.

   If the test is new, look at `{{field test.run items.details.candidates}}`
   first: what is closest on the page to the element it did not find. Then
   read the run itself, as in step 5, and say that you had nothing to compare
   it with.
3. **Ask where they part.**
   `{{call timeline.diverge {"run": "<run>", "baseline": "<baseline>"}}}`.
   - `{{field timeline.diverge first.line}}` says it in one line.
   - `{{field timeline.diverge first.kind}}` is
     `{{value timeline.diverge first.kind changed}}`,
     `{{value timeline.diverge first.kind missing}}` (only the baseline has
     the event) or `{{value timeline.diverge first.kind extra}}` (only this
     run has it). A change from one sort of event to another, such as from a
     request to a change of the screen, is a missing event too: the app did
     the second because it never did the first.
   - `{{field timeline.diverge same_inputs}}` decides what you look for. When
     it is false, look for the change that did this. (It is false too when
     Spul does not know the inputs of one of the runs.) When it is true, no
     change did: the app depends on something it did not declare, such as
     random bytes, the real time or the order of a race.
   - An `{{field timeline.diverge outcome}}` of
     `{{value timeline.diverge outcome same}}` means that the app did what it
     did before, so the test's own expectation has changed.
4. **Go to the deepest cause.** `{{field timeline.diverge first.causes}}` runs
   from the nearest cause to the deepest. If the reply has
   `{{field timeline.diverge handles}}` the chain was cut: ask again with a
   larger `{{param timeline.diverge max_bytes}}`. Take the last one: its
   `{{field timeline.diverge first.causes.process}}` is where to look, and its
   `{{field timeline.diverge first.causes.line}}` what differs there. The same
   call can be listed more than once, for each time it was made. Without
   causes, the first difference is the cause, in
   `{{field timeline.diverge first.process}}`.
5. **Look at what led to it.** Read a few events before that cause's
   `{{field timeline.diverge first.causes.seq}}`:
   `{{call timeline.query {"run": "<run>", "from_seq": "<from>", "to_seq": "<to>"}}}`.
   They name the request, query or job the code was in. What is missing from
   this run is in the baseline: query `{{field timeline.diverge baseline}}`
   around `{{field timeline.diverge first.causes.baseline_seq}}`, or around
   `{{field timeline.diverge first.counterpart.seq}}` when there are no
   causes. To see the screen
   before, read `{{field timeline.diverge first.frames.before.handle}}` with
   `{{tool handle.read}}`; the frame after it has one too.
6. **Fix the cause.** Change the code of that process, at that request or
   query, not the place where it showed. When the inputs were the same, take
   the dependency away, or use a source that Spul controls: the language's
   ordinary clock and random numbers, not the operating system's random
   bytes.
7. **Try the fix from there.** A fork replays the test up to a point against
   the app as it is built now, in seconds. `{{call build.run}}` first, then
   `{{call session.fork {"run": "<run>", "seq": "<seq>"}}}` with the first
   difference's `{{field timeline.diverge first.event.seq}}`, or
   `{{field timeline.diverge first.frames.before.seq}}` when the event is
   missing. It stops just before the action the difference came from. Do that
   action: `{{tool act.perform}}`, `{{tool app.open}}` when it was the page's
   first load, or `{{tool http.send}}` in a test without a browser. Check what
   the test expects with `{{tool assert.state}}`, and end it with
   `{{tool session.end}}`. Skip this when the inputs were the same: one good run
   shows nothing there.
8. **Run the tests again.** `{{call test.run {"selection": "affected"}}}`. When
   the inputs were the same, commit the fix if you may, and
   `{{call test.run {"selection": "all", "filter": "<target>"}}}` twice: only
   the second has a run to be compared with. It must pass with no reason
   beside it. A race can hide for longer, so run it a few times more.

{{only cli}}
A fork is a session, so it needs one daemon for all its commands:
{{skill spul-run-tests}} says how to keep one.
{{end}}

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
