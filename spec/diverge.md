# The divergence contract

`timeline.diverge` (`DivergeParams`, `DivergeResult` in
[`protocol.schema.json`](protocol.schema.json)) aligns a run's timeline with
a baseline's and reports the first event that differs, in one line.

## The baseline

Without `baseline`, it is the accepted baseline: the last passing run of the
same test (`Run.test`) on the same platform (`Run.platform`, web when
absent) at the nearest ancestor commit (`Run.commit`) of the run's commit,
never chosen by branch name. The same platform is the same `name` and the same
`browser`: two browsers do not ask for the same things, nor say the same of
them. A run that does not say its browser may be compared with one in any.

A run on changed files is of no commit's code. It starts from the commit
that was checked out (`Run.changed_from`), and its baseline is the first of
these that exists:

1. the last pass before it on the same inputs (the same `dep_hash`), as then no
   change can be what made them differ;
2. the accepted baseline of the commit it started from;
3. the last pass before it that is itself on changed files, and whose
   `changed_from` is that same commit or an ancestor of it, or that names no
   commit, as outside git or where the run was recorded before it said.

A run of a commit's code with no accepted baseline has the third too. So a new
project has a first divergence before its first commit. All of them are of the
same test, platform and browser. Of runs that started at the same time,
the one the store lists first is before the other.

With none, the call fails with `not_found`.

## What is compared

The two timelines are walked in `seq` order, skipping events that never
take part:

- `frame` events, which are evidence and are reported in `frames`;
- network events marked `periodic` (declared polls);
- `clock` events of kind `escaped`, which are reported as nondeterminism;
- service events that belong to declared periodic work: a job whose `job`
  is one of its service's `periodic` names, as `spul.toml` declares them
  now. Only the job's own events are left out: a query or a call it makes
  still counts;
- `span` events, spans imported over OTLP, which run on real time and may
  be sampled: they are detail under the events they hang from, never
  compared ([services.md](services.md));
- the end of a request that a page made and cancelled (`error` is
  `NS_BINDING_ABORTED` or `net::ERR_ABORTED`), where the other run made
  the same request and has no end of it. A browser does not always say that a
  request was cancelled. The same request is the one that was first made with
  the same method and URL, as compared below, and has as many like it before
  it in its run. What this gives up: a request that one run cancelled and the
  other still waited for when it ended is no difference by itself.

Two events match when their `stream` is the same and their bodies are equal
after leaving out the fields that differ between any two runs:

- on every event: `seq`, `t`, `run` and `cause`, and in `origin` the
  trace ids (`trace_id`, `span_id`, `parent_span_id`). `origin.process`
  is compared, except that `browser`, `spul` and no origin read as the
  same: the stream already tells them apart, and a run recorded before
  the browser's events had origins still compares;
- on the network stream: `request` (the browser's id), `duration_ms` and
  `from_cache`;
- on the service stream: `duration_ms`, and a job's `id`, which queues
  number as they like.
- on the network stream, each run's own app origin in `url`: the origin
  of the run's first `http` or `https` request that no service made (the
  page its first `app.open` loaded), without userinfo and in lowercase, reads as `{app}`,
  as tapes store it, so runs that serve the app on different ports
  compare. Only a whole origin is replaced.
- on the clock stream, how many timers an `advance` event says `fired`:
  frameworks set timers for themselves, and whether one is set before the
  clock moves or just after is the machine's doing. What a timer did is
  among the other events.
- on the clock stream, a `start` event's `wall` when its `mode` is `real`:
  a real clock starts at whatever the time was. A virtual clock's start is
  pinned, so it is compared in full.

When both runs are on a virtual clock (their `clock` `start` event has
`mode` `virtual`), events that follow one another with the same `t` and
the same `cause` (no `cause` counts as the same) form a block. The block's
network and service events are concurrent: their order is the browser's
and the operating system's, not the app's. They are one group, even with other events between them, compared
as a whole without regard to order, so two groups match when every event
in one matches its own event in the other. The group comes first, then the
block's other events in `seq` order. A real clock gives no two events the
same `t` on purpose, so there every event stands alone.

Whether an answer comes in the moment that asked for it or in a later one
is the machine's doing too: the clock does not wait for a picture to load.
So on a virtual clock these can be late: the end of a request that the
page made, the next step of a redirect, and what services did for an
action, their calls to one another included. An answer or a redirect's
step can stand anywhere after its request. What a service did can stand
anywhere after a request with the same `cause` that had no answer yet when
its moment began. A service can also say that it answered after the page
has the answer: anywhere after it says that it was asked, or could have
said so.

What can be late ends no block of another `cause`: it is in the last block
of its own `cause` in its moment, or is one itself. Where the runs do not
match, an event that is late in one run matches its equal in the other,
unless both runs have as many of its equals still to come: those are each
other's match.

A request that the page makes is never late, so the order of requests made
in different moments counts. What this gives up: the comparison does not
see that an answer came before an action in one run and after it in the
other, nor, while a request waits, in what order services worked for its
`cause`. A stream that never ends waits to the end of the run. A request
that the page makes only once a late answer is there still differs when
that puts it in another place.

Whether the first difference is `changed`, `missing` or `extra` is told by
where the runs line up again. Where they do not, and both have an event
there that cannot be late, only such events are looked at. An answer or a
service's event that differs is `changed` when the other run has one about
the same thing, as below, that is late.

A query, a job or a request that a service makes by itself, with no `cause`
and no `trace_id`, can fall
anywhere among the events with the same `t`: a queue that looks for lost
jobs, or a query made while the service starts. So on a virtual clock such
an event ends no block. All those with one `t` are a group of their own,
compared after everything else with that `t`: what the test saw is reported
first.

Tree events compare by the tree they leave, not by how the probe split
changes into diffs, which follows real frame timing. Where the tree is
known after a tree event (after a full snapshot, or a diff whose first op
is `root`, and the diffs that apply after it), the event compares as the
whole tree without node ids, and its versions do not count. A tree event
followed at once by another tree event with the same `cause` (no `cause`
counts as the same), both leaving a known tree, is not compared: the
later one carries the tree they reach together. In a block, service events
between them do not count, and nor does what a service did by itself, since
their place is not the app's. Any other
event between them keeps both, so a state the app shows and takes back still counts.
Where the tree is not known (no root yet, an op that does not apply), a
diff compares by its `ops` alone. A body stored as a blob, such as the
evidence snapshot at a failure, compares by its hash and leaves the tree
as it was. A divergence in a tree names the first place the two trees
differ in what a node is (its role, name, value, states and actions), and
only when there is none, the first place they differ in bounds.

Blob hashes (`response_body`, `request_body`, a `BlobRef`) compare as
values, so a changed body is a changed event. The first event that does not
match is `changed` when both runs have one there, `missing` when only the
baseline does, and `extra` when only the run does. In a group that does not
match, it is the first event in `seq` order left without a match in its
own run, paired with the baseline's first unmatched event when both runs
have one. `aligned` counts the events matched before it, including those
matched in its group. When the run without an event is inside a group,
its frames are those around the end of its group.

### An app's own code

When the code of an app changes, so do the files it is built into, and a
page asks for those before it shows anything. That they differ is the change
that was made and not what it did. So unless `same_inputs` is true, the two
timelines are first compared without them:

- the events, in the browser, of a `GET` for a file: a request to the run's
  own app origin that was answered with a 2xx or 304 status and a script, a
  stylesheet, a font, WebAssembly, a source map or what Nuxt says of its builds
  (`/_nuxt/builds/`). Of a redirect, only the step to such a file;
- a service's `request` events for the same path as such a request, which are
  the service handing the file out;
- the `response_body` of HTML (`text/html`) or React's server components
  (`text/x-component`) that a `GET` in the browser had from the app origin,
  as it names those files. What a page shows is in its tree. The rest of the
  event is compared.

A path that was answered in any other way in either run, such as with a 404, is
compared in both: the app misses the file. A file left out still stands
between two tree events, so what the app shows while it loads one counts.

Only when that finds no difference are they compared in full, so a change that
reached nothing else is still reported. `aligned` counts the events matched
in the comparison that the reply is from.

## Following the cause

The walk above finds the first event that differs, or the first group
that does not match. When it happened in a service, it is where the
trouble started and not what the test saw, so the report starts from what
the test saw and follows the trace back to it. That is so when the first
difference is an event of a service with a `trace_id`, or when any event
its group leaves without a match, in either run, is one; the first such
event, this run's before the baseline's, names the trace. The events of
that trace that differ are gathered in both runs, and `first` is the first
of these that exists:

1. the first tree event among them, when the trace changed the screen;
2. the first event among them that did not happen in a service, such as
   the response the browser or `http.send` received;
3. the first difference itself, as the walk found it.

`kind`, `event`, `counterpart` and `frames` are that event's; `aligned`
still counts the events matched before the walk's first difference. Any
other first difference is reported as it is.

The trace is followed within each run, by the `trace_id` it has in that
run, and never compared between runs. Everything before the first
difference matched, so the same trace in the other run is the one at the
same place there, counting traces in the order their first events come.
The exception is an action only one run has: when the walk finds `extra`
or `missing` and the actions that started the two traces differ, the other
run has no such trace, and `first` is the action itself.

The two traces' events are paired without regard to order, in three
rounds, each in `seq` order: those that match, as above; then those about
the same thing (the same process, stream, kind and step, and the same
method and URL, path, database and statement, or queue and job); then
those of the same process, stream, kind and step. A step is a request or
its end, whichever way it ended, or a job's `queued`, `started` or end. A
pair of the later rounds is `changed`, an event left alone is `extra` or
`missing`, and both differ. The events stand in this run's order, and one
only the baseline has stands just after the nearest event before it that
has a pair.

When `first` has an origin, the reply names its `process`, and `causes`
lists the events of its trace that differ and stand before it, each as
its process, a one-line report and its `seq` in each run. A service's
event in the same block as `first` is among them wherever it stands,
furthest when it stands after. The list runs
from the nearest cause to the deepest, so a changed total on screen reads
as the pricing service's response that changed and then the query behind
it that returned another row. It holds at most 32; past that, the ones in
the middle are left out. Each `Cause` names an event that exists in at
least one run. An event with no trace has no `causes`. A query's report
says which request its service was answering, unless `first` or one of the
causes is a request for the same method and path, or its answer. All that
one action asks of a service has the same trace and span, so the report
names the one request of the trace that the service was answering then, and
none when there were several.

## The reply

`line` is the one-line report CI prints for a failing test. When there are
`causes`, it goes on to say them, each after `because`, from the nearest to
the deepest, saying once what several say in the same words; where they do
not all fit, it keeps the deepest and says how
many it left out, those past 32 included. A body stored as a blob
(`request_body`, `response_body`, a query's `result`) that is JSON in both
runs is read, so the line names the first place the two bodies differ and
not their hashes. Of two long texts that begin the same, the line shows the
part around the place where they differ. `frames` gives
the frame events just before and after the difference in each run, by run,
seq and blob hash. `same_inputs` is true only when both runs have a
`dep_hash` and it is the same; when it is true and the outcomes differ, the
difference is undeclared nondeterminism, and `nondeterminism.escaped` names
the dependency that escaped where Spul can tell (an escaped clock source,
a pass-through request).
