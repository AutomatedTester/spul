# The agent contract

Agents use Spul through the same protocol as every other client: the CLI,
the live view, the TypeScript client and an MCP server are equal clients
of one set of methods. This file fixes what makes the protocol fit for an
agent: replies of a known size, errors that say what to do next, sessions
that branch and become tests, capabilities the daemon enforces, the list
of gaps a change leaves, and how MCP tools and CLI commands map onto
methods. The shapes are in [`protocol.schema.json`](protocol.schema.json);
the names below are its `$defs`.

## One method, one tool, one command

Every protocol method (`Method`) has exactly one MCP tool and exactly one
CLI command, and neither exists without a method:

- The MCP tool's name is the method's with each `.` replaced by `_`
  (`McpToolName`): `session.new` is `session_new`, `timeline.diverge` is
  `timeline_diverge`. Its input schema is the method's params definition
  (`Method`'s params `$defs` entry) and its output the result definition,
  both taken from this schema, so a new method appears in MCP, the CLI
  and the TypeScript client together. Every params definition is an
  object. The MCP server bundles each one with the definitions it refers
  to, and turns a top-level `oneOf`, `allOf`, `not` or `if`/`then`/`else`
  (as in `ClockAdvanceParams`, `AppLifecycleParams` and `HttpSendParams`) into plain optional
  properties, since some MCP hosts take no combinator at the top of an
  input schema; the daemon still checks the original.
- The CLI command is `spul` followed by the method's name split at the
  `.`: `spul session new`, `spul timeline diverge`. Each top-level param
  is an option of the same name with `_` read as `-` (`--max-bytes`); an
  object or array param takes JSON, and so does a param of any type, such
  as `http.send`'s `body` (`spul http send --body '"text"'`). `--json` prints the method's result as
  JSON, exactly as the protocol returns it, and an error as the protocol's
  `Error`. `json`, `daemon` and `help` are the CLI's own options, so no
  method has a param of those names. The CLI's existing short commands
  (`spul test`, `spul build`, `spul diverge`) stay as shortcuts for
  people: given a verb (`spul test run`) they run the method, given only
  options they keep their present meaning.
- What a bounded reply cut (see below) is an MCP resource behind its
  handle, read through `handle.read`, not inline text.

`Method::mcp_tool` and `Method::cli_command` in Rust, and `mcpToolName`
and `cliCommand` in `client/ts`, give the names; tests check that every
method is a lowercase noun and verb, maps to a distinct tool and command
and back, and takes an object without a reserved name.

## Bounded replies

Every method whose reply can grow (`BoundedMethods`) takes `max_bytes`,
262144 when absent, and its reply never exceeds it. The reply reports its
size in `bytes`. Where it had to cut, it leaves a smaller form in place
(a subtree to its depth, the first events, the first items) and lists a
`Handle` for each part it left out in `handles`. `handle.read`
(`HandleReadParams`, `HandleReadResult`) returns a part by its handle, in
the shape it would have had in place, bounded and cut the same way.

A handle is opaque and carries its own origin (the run or session, and a
tree's version), so `handle.read` needs nothing else. It lasts as long as
the run it came from; a `tree.get` or `act.perform` handle lasts only
while the tree keeps that version. An unknown or expired handle fails
with `not_found` and no next call.

On the results where `bytes` and `handles` are optional (`RunResult`,
`TimelineQueryResult`, `DivergeResult`, `ContractCheckResult`,
`ActPerformResult`), absent means nothing was cut; daemons that predate
this contract leave them out. Handles are the one way to page a cut
reply: `timeline.query`'s `next_seq` still says where the next page of
events starts, and its handle reads the same events; `timeline.diverge`
still leaves large values as blob references, which are not handles, and
cuts its chain of causes. A `timeline.diverge` budget below the smallest
reply it can give fails with `invalid_params`, whose next call is the
same call with room for it.

Stored bytes are read by handle too: a divergence's frames
(`FrameRef`) carry a `handle` whose `handle.read` gives the image in
base64, with its `media_type` (`image/png`). Bytes are never cut; ones
over `max_bytes` fail with `invalid_params` as above.

## What the app sent

`request.list` (`RequestListParams`, `RequestListResult`) gives the HTTP
requests of a run, with what each one sent: the order a page posted, or the
link in the email a service handed to its mail provider. It reads the run, so
it works on a session's run so far as on a finished one, and it waits for
nothing: an action has already settled when it answers, and its requests and
what they sent are known by then. A page's request can still say `request` for
a moment after the page has its answer, until the browser has said so too.

While the session lasts, each body is as it was sent. Once it has ended, they
are as the run has them: without passwords, and without what `redact` names
([world.md](world.md), "Redaction").

A request is listed once, however many steps the run has of it. A `handle`
reads a body that is not text, or is too long to be in the list. One whose body
the run does not have says so with `unread`, so that a test never takes it for
one that sent none. That is so for a page whose network no world gates, for a
body the browser would not hand over, and for runs of a Spul older than this
method. A body that a page sends as a stream is the exception: Chrome does not
tell it from none, so it is listed as none.

A service's requests to ask whether another is ready are not in the run, and
not in the list. Nor are those a service with no probe sends past the world.

## Actionable errors

Every error (`Error`) says what kind of failure it is and lists the valid
next calls (`NextCall`), each with the params that would work where Spul
can tell and a one-line `why`. A locator that matched several elements
lists them as `candidates`; any other value that named nothing (a test, a
run, a service) lists the values that would have as `choices`, closest
first. A `capability_denied` error lists the capabilities the call needed
as its `choices`.

An error whose problem has a code names it in `error_code`, in words, such as
`no-browser`. So do the items of `build.run` and `test.run`, the run itself
(whose `reason` then says what went wrong when no item can, such as when it
found no tests), and an assertion that a problem with the test's setup made
fail. The code is optional. A released code is never used for another problem,
and codes are added at any time, so accept one you do not know.

A tool error (`tool_error`, `not_implemented`, `not_idle`) is never a pass
or a fail. `capability_denied` is not the app's failure either: the
session was set up without what the test needs, so harnesses report it
as a tool error.

## Capabilities

`session.new` takes the capabilities to grant (`Capability`): without
`capabilities`, all are granted, as before. With it, only those are, the
reply lists them, and a call that needs another fails with
`capability_denied` naming it. The daemon enforces them, whichever client
asked, so an MCP session has exactly the protocol's capabilities. A
daemon that does not enforce them yet leaves `capabilities` out of its
reply.

| Capability | Lets the session |
| --- | --- |
| `pass_through` | reach the real network, through declared pass-through hosts or an open network |
| `record` | record tapes |
| `real_clock` | run on a real clock |
| `promote` | write test code with `session.promote` |
| `fork` | branch sessions from its runs with `session.fork` |

The daemon checks them at these points:

- `session.new`: it fails with `capability_denied` before the session
  starts when the resolved world needs a real clock without `real_clock`,
  record mode without `record`, or an uncontrolled network without
  `pass_through`. A repository with no `[world]` table runs on a real
  clock and an uncontrolled network, so it needs both `real_clock` and
  `pass_through`; a world with `network = "open"` needs `pass_through`.
- During a run: a world with pass-through hosts still starts in a session
  without `pass_through`, but those hosts are closed to it. A request to
  one is refused, in record mode too: it is a `refused` network event and
  the app's failure ([world.md](world.md)), never sent to the network,
  never written to a tape and never an error of the call that caused it.
- `session.fork` and `session.promote`: the call fails when the session
  it acts on lacks `fork` or `promote`.

Capabilities are a ceiling, not a sandbox: whoever starts the daemon can
cap them for every session with `spul up --capabilities`, and
`session.new` and `session.fork` grant no more than that. An MCP server
starts its sessions under the ceiling of the daemon it talks to.

A test script may start a daemon of its own, as a suite with its own
harness does. So that this does not lift the ceiling, a capped daemon sets
`SPUL_CAPABILITIES` to its ceiling for every build and test command it
runs (a comma-separated list as `--capabilities` takes, or `none`), and a
daemon any `spul` command starts with that variable set grants no more
than it lists, whatever its own `--capabilities` says. A value that is no
such list is a bad request (exit code 2), never no ceiling. In the same way
a daemon that records tapes sets `SPUL_RECORD_TAPES=1`, and a daemon
started with that records too. A harness that opens its app somewhere else
to record, or runs its tests one at a time, reads the same variable. A
session's services are given neither. A script that takes the variables out
of its environment is not held: they keep a ceiling from being lifted by
accident, not by the project's own code.

## Forking and promoting

`session.fork` (`SessionForkParams`) branches a new session from a point in
a finished run (a `seq`): the daemon restores the nearest snapshot at or
before it and replays the run's actions (`app.open`, `act.perform`,
`clock.advance`, `snapshot.restore`, and the ones Spul records on the
action stream itself: `app.lifecycle`, `http.send` and `component.mount`,
by their `event`) up to the last one that ends at or before `seq`, in the
run's world and against the code as it is now, then hands the session
over. Forking a live run fails with `invalid_params`.
A `component.mount` that failed with `not_actionable` had already opened
its harness page, so it is replayed too, and the replay goes on whether
it fails again or mounts against the fixed code. So is an `act.perform` that
failed after its press, such as a `check` that did not check the box, and an
`app.lifecycle` `back`, `forward` or `reload` that had no page to go to.
If the replay cannot find an element it acted on, the fork fails with
`not_found`, whose next call is `timeline.diverge` on the forked run. A
forked session never has more capabilities than the session that made
the run; asking for more fails with `capability_denied`. It runs in the
run's test's world, but its run is not a run of that test: it never
becomes the test's baseline. Its network answers from the test's tape,
on a recording daemon too, and a fork never writes it: a request the
tape does not hold is refused, as in any replay. A fork cannot
`snapshot.save` (`invalid_params`): its state is a replay's, and saved
under its test's key it would replace the snapshot the test starts from.

`session.promote` (`SessionPromoteParams`) writes a session's actions and
assertions as a test against `client/ts`, as the `e2e` suite writes them:
the `// @live` header, elements by role and name only, no sleeps, and a
comment that links the session's run. It needs `promote` and must come
before `session.end`, which forgets the session. A session that used
pass-through network cannot be promoted, since its test could not
replay: it fails with `invalid_params`, as does a session on a daemon
that records tapes. So does a session with a `component.mount` that
failed, or an `act.perform` that failed after its press, since its test
could not repeat the session; the error's next
call is `session.fork`, to replay it against the fixed code and promote
the fork. A session that sent a request its tape did not record
("Requests that differ from the tape" in [world.md](world.md)) cannot be
promoted either (`invalid_params`): the answer it got was to another
request. The promoted test gets its own tape beside it,
named in the result's `tape`: the entries that answered the session's
requests, each tape's in its order, and promote never writes over an
existing test or tape. A promoted test runs on the daemon at
`SPUL_URL`, which a daemon sets for the test scripts its `test.run`
starts (replacing any it inherited), and opens its session with
`dep_hash` set from `SPUL_DEP_HASH`, so its run records the inputs it
checked. An npm test script and a component's tests also find in
`SPUL_PACKAGE` what their results are named after, the part of `RunItem.name`
before its first `::`: the package's name as Spul tells packages apart, or
`component:<name>`. So a test written by hand can name its session as its
result is named without repeating it. A forked session's test replays the parent's actions, then the
fork's own. A session whose browser was restored from a snapshot, as it
started, by its fork or by `snapshot.restore`, cannot be promoted: it fails
with `invalid_params`. A snapshot is kept only on the machine that saved it,
or with databases only by the daemon that did,
and is built by a setup function of the project's own harness, so on any
other machine the test would find none. The error's next call is
`session.new`, to repeat the steps from an empty browser: for the same
test when its world names no snapshot, else for none. There is no next
call when `[world]` starts every session from a snapshot. A session that
only builds its test's snapshot (`restored` is false) was restored from
nothing, so it can be promoted, but only to a test whose own world, by its
new name, names no snapshot: any other would repeat the steps on top of
one, and fails with `invalid_params` too.

## Gaps

`graph.gaps` (`GraphGapsParams`, `GraphGapsResult`) lists what a change
leaves untested, against a base commit:

- `run`: tests the change reaches in the graph, cheapest first;
- `unexercised`: new elements or transitions on affected screens that no
  test drives;
- `unverified`: changed code whose output can be corrupted on purpose
  without any selected test failing;
- `blocked`: tests not run because a contract or test they depend on
  failed first.

The base is any revision (a full or short hash, a branch, a tag); the
reply gives the commit it resolved to. Each `GapFinding` has an id that
stays the same across runs for the same base and change, the graph node it is about, a one-line
report and the next calls that act on it, such as `session.fork` of a
run that has an unexercised element on screen, where that fork could be
promoted.

## Teaching an agent

The skills, subagents and AGENTS.md block that teach an agent these methods,
and the `spul init` that installs them, are fixed in
[`skills.md`](skills.md).

## Changing it

A method, its tool and its command change together in a contract pull
request, with the schema, the Rust types in `crates/spul-protocol` and the
TypeScript types in `client/ts`.
