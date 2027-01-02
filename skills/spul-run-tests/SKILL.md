---
name: spul-run-tests
description: Builds and tests a project through Spul and reads the outcome. Use whenever you would run a build or any test in a repository that uses Spul, and when Spul answers with a tool error.
---
# Run tests through Spul

Spul runs the project's own test scripts, and only the ones your change
reaches. It gives the same run for the same inputs, so every result means
something: read all of them, and never run a test again to see if it changes
its mind.

## Steps

1. **Build what you changed.** `{{call build.run}}` builds everything. Name
   what you changed in `{{param build.run targets}}` to build only that. When
   one of `{{field build.run items}}` is a
   `{{value build.run items.outcome fail}}`, fix that first: its
   `{{field build.run items.reason}}` has the compiler's error.
2. **Run the tests your change reaches.**
   `{{call test.run {"selection": "affected"}}}`. It leaves out what has not
   changed since it last passed. `{{param test.run filter}}` keeps the
   targets whose id contains a text, such as a package's name. It does not
   look at the names of tests, and one that fits no target runs nothing, which
   is a tool error. While you work on one test, `{{param test.run files}}` or
   `{{param test.run name}}` with `{{value test.run selection all}}` runs it
   alone, and `{{value test.run selection failed}}` runs what failed last. None
   of these says that the other tests pass: run the affected ones before you
   call the change done.
3. **Read what was cut.** A long reply, or one over
   `{{param test.run max_bytes}}`, ends early. If there are any
   `{{field test.run handles}}`, a failed test may be missing from the list.
   The run has them all, one event for each item:
   `{{call timeline.query {"run": "<run>", "streams": ["log"]}}}`, with
   `{{field test.run run}}`. If that has a `{{field timeline.query next_seq}}`,
   go on from there with `{{param timeline.query from_seq}}`.
4. **Sort every item.** Use its `{{field test.run items.outcome}}` and
   `{{field test.run items.reason}}`, as the table below says. Do not go by
   `{{field test.run outcome}}` alone: it is a fail when one test failed, even
   if others could not run.
5. **Find each failure's cause.** Use {{skill spul-read-divergence}} before
   you change any code. A test that passed with a reason needs it too.
6. **Clear what kept a test from running.** For each item that Spul could
   not tell, its reason names what is missing, such as a service that did not
   start or a browser that is not installed. Put that right if it is yours to
   change. If not, report it. A daemon that is already up reads the `[world]`
   of `spul.toml` only when it starts, so start it again after a change there.
7. **Run them again after the change.**
   `{{call test.run {"selection": "affected"}}}` runs what did not pass, and
   what your change reached. Sort every item again. Once a change is
   committed and passes, `{{call test.run {"selection": "all", "filter": "<target>"}}}`
   for what it touched: only a run of committed files can be what a later
   failure is compared with, and the affected tests are unchanged by then.

## What an item means

| Outcome | Reason | It means |
| --- | --- | --- |
| `{{value test.run items.outcome pass}}` | none | It passed. |
| `{{value test.run items.outcome pass}}` | starts with "undeclared nondeterminism" | It passed, but did something else than last time on the same inputs. That is a finding, and Spul says it once: the next affected run calls the test unchanged. |
| `{{value test.run items.outcome fail}}` | what failed, then the first divergence where its run has one | The app or the test is wrong. |
| `{{value test.run items.outcome skipped}}` | "unchanged at ..., passed last run" | It passed before, and nothing it depends on has changed. |
| `{{value test.run items.outcome skipped}}` | starts with "blocked" | Something it depends on failed. Fix that, and it runs. |
| `{{value test.run items.outcome skipped}}` | anything else, or none | The test skipped itself, so it checked nothing. |
| `{{value test.run items.outcome tool_error}}` | what went wrong | Spul could not tell. Not a pass, and not a fail. |

## When Spul answers with an error

An error is not a result either. Its `{{field Error data.kind}}` says what
kind it is, and each of `{{field Error data.next}}` is a call that would
work, with why. Try those first. `{{field Error data.choices}}` lists the
names that exist when yours did not.

`{{value ErrorKind capability_denied}}` means that a person has not allowed
the session to do that. Report it. Do not look for a way around it.

{{only cli}}
## Calls that belong together

Without `--daemon`, each command runs a daemon of its own and stops it, and
what was open there is gone. That is fine for tests and for reading runs,
which are kept on disk. A session lives in one daemon, and so do the handles
of a cut reply, so to use them, start
`{{command up --listen 127.0.0.1:0}}` in the background first. It prints the
address it listens on. Give that to each command as `--daemon <address>`, and
stop it when you are done.

A command exits with 1 when something failed or two runs differ, 2 for a call
that was wrong and 3 when Spul could not tell. A 0 from a test run does not
say that every test ran: read the items.
{{end}}

## What to report

Say how many passed, name each test that failed with its cause, and name each
one that Spul could not tell with its reason. "All tests pass" is true only
when nothing is left in the last two.

## Never

- Run a failed test again without a change, to see whether it passes.
- Add a sleep, a wait, a retry or polling. Spul answers once the app has
  settled.
- Find an element by CSS selector, XPath or test id. Use its role and name.
- Run the test runner itself, such as `npm test` or `pytest`: its runs have
  no baseline to compare with.
- Count a tool error as a pass or a fail, or skip a test to get rid of one.
