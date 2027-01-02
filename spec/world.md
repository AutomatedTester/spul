# The world contract

A test's world is everything outside the app's code that can change what
it does: the network, the clock, randomness, the device and the browser's
stored state. The `[world]` table controls it. The shapes are in
[`world.schema.json`](world.schema.json) (the `[world]` table and tapes),
[`timeline.schema.json`](timeline.schema.json) (network and clock events)
and [`protocol.schema.json`](protocol.schema.json) (clock and snapshot
methods); the names below are their `$defs`. The clock probe is in
[`probe.md`](probe.md) and `timeline.diverge` in [`diverge.md`](diverge.md).

## The `[world]` table

`spul.toml`'s `[world]` table (`World`) declares the world. Zero config
is still the default: with no `[world]` table nothing is controlled
and every run declares its nondeterminism. With the table, every
field has a default that controls its part of the world:

| Field | Default | Means |
| --- | --- | --- |
| `network` | `gated` | Every request is answered by a fixture, a tape or a pass-through host. |
| `fixtures` | none | Canned answers, by name. |
| `tapes.dir` | `tapes` | Where a package keeps its tapes. |
| `tapes.slice` | `slice` | The slice whose services answer while a test's tape is recorded. |
| `tapes.requests` | `report` | What a request that differs from the taped one does: `report` or `fail`. |
| `tapes.varies` | none | Body fields that are not compared with the tape's. |
| `pass_through` | none | Hosts that reach the real network. |
| `polls` | none | Requests that are periodic work. |
| `clock.mode` | `virtual` | Time moves only on `clock.advance`, and a little as an action settles. |
| `clock.soon_ms` | `300` | How soon a timer the page sets must fall due for an action to run it before it settles ([`probe.md`](probe.md), "Due soon"). `0` turns it off; at most `1000`. |
| `clock.start` | `2000-01-01T00:00:00Z` | The virtual clock's first wall time. |
| `seed` | `0` | The seed for the page's `Math.random` and `crypto.getRandomValues`, and for what the services draw at random ([`probe.md`](probe.md)). |
| `device` | the browser's | Locale, time zone, viewport and more (see "The device"). |
| `headers` | none | Headers the app's servers get with each request of the browser (see "Headers"). |
| `cookies` | none | Cookies the browser has as the app opens (see "Cookies"). |
| `snapshots` | none | Named snapshots and the setup functions that build them. |
| `snapshot` | none | The snapshot each test starts from. |
| `slice` | none | The slice whose services run for real ([`services.md`](services.md)). |
| `faults` | none | Faults the world injects into calls. |
| `redact` | none | Header values and body fields that are never written. Passwords need no setting (see "Redaction"). |
| `overrides` | none | Per-test changes. |

Times are RFC 3339 strings. In TOML, quote them: a bare TOML datetime is
not a string and is rejected.

### Answering a request

With `network = "gated"`, the network layer answers each request in this
order:

1. A fixture whose `match` fits. `method`, when given, compares without
   regard to case. `url` is a glob over the whole URL, where `*` matches any
   run of characters (including `/` and `?`) and nothing else is special.
   When several fixtures fit, the one whose glob has the most characters
   that are not `*` wins; a tie is a tool error. A fixture that serves a
   directory fits only what it can answer (see "Serving a built app").
2. A `pass_through` host: the request goes to the real network, and the run
   declares it as nondeterminism. Pass-through requests are never written
   to a tape nor answered from one. In a session without the
   `pass_through` capability ([agents.md](agents.md)) these hosts are
   closed: the request is refused as in step 4, in record mode too.
3. The test's tape, in replay: the first entry not yet used with the same
   method, URL and body, or else the first with the same method and URL,
   and the run says how the request differs (see "Requests that differ from
   the tape"). So calls that arrive in another order than they were recorded
   in each get their own answer.
4. Otherwise the request is refused. It is recorded as one `refused`
   network event naming its method and URL (the browser's own fetch error
   for it is not recorded as a second, `error`, step), and the test fails
   with that name. A refused request is the app's failure, never a hang and
   never a tool error.

#### Serving a built app

A bundler writes an app as a directory of files whose names carry a hash of
what is in them, so they cannot be listed one by one. A fixture whose
response has `dir` serves the whole directory, as a static host does:

```toml
[world.fixtures.shop]
match = { url = "http://shop.test/*" }
response = { dir = "examples/shop-react/dist", fallback = "index.html", except = ["/api/*"] }
```

It fits a request only when it can answer it, so the app's own calls to an
API on the same origin go on to the next fixture that fits, a service in the
slice or the tape:

- Only `GET` and `HEAD` fit.
- The URL's path, without its query and with escapes decoded, less `base`
  (`/` unless given), names a file in `dir`. A path that names a directory
  answers with the `index.html` in it. A path outside `base`, or one that
  leads out of `dir`, names nothing.
- When it names nothing and the request loads a page (a navigation, of the
  tab or of a frame), `fallback` answers, with status 200. That is how a
  deep link into a single-page app opens. A path that `except` matches (a
  list, where `*` matches any run of characters) never gets it, for pages the
  server gives on the same origin, such as a download or a sign-in. A script, a picture or a `fetch`
  never gets the fallback, so a missing chunk is refused by name and does
  not come back as a page of HTML.

The content type comes from the file's extension, as a static host gives it;
`headers` adds to the answer and replaces what it names. `status` cannot be
given. The build graph hashes every file in the directory. When the
directory is where a package's build writes (its `dist`, or the directory its
framework's own build uses), the test depends on the package's build instead,
as with `file`, and the directory need not be there before it. A `dir` that is not there is a tool error
that says so.

One request is the browser's, not the app's: a browser's own request for a
page's icon, which it makes when it likes, so that one run may have it and
the next not. That is the icon of a `<link rel="icon">`, or `/favicon.ico`
where no element, script or navigation asked for it. It is not recorded. A
fixture or a pass-through host answers it. A tape or a service does not, and
no fault counts it, as that would change what the page gets. With no other
answer it gets an empty `404`. It is never refused and never written to a
tape, so a tape recorded in one browser replays in the other. An icon that
the page itself asks for, through `<img>` or `fetch`, is the app's and
follows the order above.

A request that reaches the network without passing the gate (a gap in the
browser's interception) is a tool error naming it, never a pass.

In record mode, fixtures and pass-through hosts answer as above, and every
other request goes to the service it names, when the recording slice runs
it (see "Services in the world"), or else to the real network, and is
written to the test's tape.

`polls` declares periodic work: settling never waits for a matching
request, and divergence does not count them. A poll still needs an answer
from the list above.

### Holding responses

In replay, the responses the gate gives itself (from a fixture, a tape or an
`answer` fault) reach the page in a fixed order, so two runs of a test see the same
responses at the same points:

1. **In request order.** The gate holds each response it gives and
   releases them one at a time, in the order the browser sent their
   requests. It releases the next one only once the browser has finished
   delivering the one before (its response completed, or its request
   failed or was cancelled) and, if a `fetch`, an `XMLHttpRequest` or a
   script element that runs as soon as it comes asked for it, the page has
   taken it. A redirect the browser follows is
   finished when its next hop arrives, and that hop keeps the request's
   place in line. Concurrent fetches therefore resolve in the order the
   page started them.

   The page has taken an answer once it has read the body, or run the script
   or heard that it failed, and then run the tasks that this set off, as far as its probe can tell ([probe.md](probe.md),
   "Answers the page takes"). So what a page does with one answer comes
   before the next: when it gives up on a second request because of the
   answer to a first, the second is not answered, whether or not its answer
   was ready. The probe also says when the page has given up on a request.
   The next one goes at once then, as Firefox reports nothing for a request
   the page aborted while it waited. Where no probe can say (a worker, a page
   that has gone), the browser's word is enough. If either has not had its
   say one second after a response was released, the next one goes anyway.
   When that was the page (a synchronous request holds it up, say), the
   browser's word is enough until a page says something again.
2. **Not during an action's input.** While the daemon dispatches an
   action's input (`input.performActions` for a click, a key or a scroll),
   no held response is released, and the dispatch starts only once the
   response released last has been delivered and taken, as above (or that
   second has passed).
   Release resumes once the dispatch returns, so a response never lands
   between an input's events, and the page handles the input before any
   response that was waiting. A dispatch still running after one second
   (its page waits for a response while it handles the input, with a
   synchronous request, say) gets release resumed while it goes on.
   Navigation (`app.open`) and
   `clock.advance` do not hold: the requests they cause are what the page
   is waiting for.

A document's own response (a navigation's) is never held: the new page
replaces the one the waiting responses were for. Responses from the real
network (pass-through, and every request in record mode) are not held:
their timing is already declared nondeterminism. Nor is the empty `404`
for a browser's own request for a page's icon. A response still held when the test
ends is released then, all at once, like any other request the gate
still holds.

### Tapes

A test's tape is `<package>/<tapes.dir>/<suite>/<test>.json`, where
`<package>` is the directory of the package that owns the test (such as
`e2e`), `<suite>` is the suite file's path within the package without its
extension (so `suite/runs.test.ts` gives `suite/runs.test`), and `<test>`
is the test's name with each character outside `A-Za-z0-9._-` replaced by
`-`. When a test's name does not say which suite file it is in (the names
`node:test` reports, such as `@spul/e2e::runs > lists them`, do not), the
tape is `<package>/<tapes.dir>/<test>.json`, where `<test>` is the part of
the name after `::`. A component's test, `component:<name>::<title>`
([`components.md`](components.md)), is owned by the package its `module`
is in, the nearest directory at or above it with a `package.json`, or else
the repository's root. Its tape keeps the component in its name:
`<package>/<tapes.dir>/component-<name>--<title>.json`. The tape a snapshot
is built from (below) is the package's, whichever of its tests builds it. Two tests that map to the same tape path are a tool
error when recording. The build graph hashes tapes as their package's inputs, so
a re-recorded tape is reviewed with the test change that needed it.

The app's origin is the origin of the session's first `app.open` to a
network URL (not `about:blank`): the app
under test, which a suite often serves on a port chosen per run. A tape
writes that origin as `{app}`, so `http://127.0.0.1:41733/runs` is taped
as `{app}/runs`, and in replay `{app}` stands for the current session's app
origin. A tape therefore replays whatever port the app is served on, and
in replay the app need not be served at all: the session opens any origin
nothing else uses, and the tape answers it before the browser connects.
Requests made before the first `app.open`, and requests to any other
origin, are taped as they are, and an entry that names the app's URL as it
was still answers that URL. Divergence compares URLs the same way. The
drift job skips `{app}` entries: the app is the code under test, not a
source that drifts. It sends only `GET` and `HEAD` requests again, and says
which entries it left out: a `POST` to a payment or mail provider would
charge or write to someone, whether a page or a service recorded it. The job
has no keys, so an entry taped with a 2xx that now gets a 401 or 403 is
named as one that needs a key and could not be checked, not as drift.

A tape (`Tape`) lists its exchanges in the order they were recorded. A body
is UTF-8 text unless `encoding` is `base64`. A header sent more than once,
such as `set-cookie`, keeps each value in a list. Record mode runs the test once
with every request passed through and writes the tape. The nightly drift job
replays each tape's requests against the real source and reports a response
whose shape changed.

A session that only builds its test's snapshot (see "Snapshots") is
answered from, and records, a tape of its own: the tape of the test
`<package>::snapshot <name>`, such as `e2e/tapes/snapshot-chose-run.json`
for the snapshot `chose-run` of a test in `@spul/e2e`. The test's own tape
then holds only the test's requests, and replay can build the snapshot from
an empty store. The session that runs a snapshot's check has one too, of the
test `<package>::snapshot <name> check`. A snapshot saved while recording is kept apart from those
saved in replay, and lasts only as long as the daemon that recorded it: its
setup saw the live network, and often the app at another origin, so neither
mode restores the other's. The slice it is recorded from is the one the
world of the test `<package>::snapshot <name>` names, not that of the test
that happened to build it.

### Requests that differ from the tape

A tape still answers a request whose body is not the recorded one, so an app
that sends the wrong quantity is told what the right one was answered.
Replay therefore compares the body of each request a tape answers with the
entry's:

- Two bodies that both parse as a JSON object or array are compared as
  values, whatever their content type: the order of keys does not matter,
  and a key only one of them has is a difference. Form-urlencoded bodies are
  compared field by field, any other by its bytes. A multipart body is not
  compared, since its boundary is random.
- A body on one side only is a difference. Headers are not compared.
- The app's origin inside a value reads as `{app}`, as it does in a URL.
- `redact` applies to both sides first.
- `tapes.varies` names body fields that are not compared, written as in
  `redact.fields`: `sent_at` anywhere in the body, `card.nonce` from the
  root. Few need naming: the page's and the probed services' clocks and
  random numbers are the world's, so an id or a time they make is the same
  in each run. One made elsewhere is not, such as in a service without a
  probe, or with `clock.mode = "real"`.
- A body Spul could not read is not compared, and the run lists in
  `nondeterminism` `tape <path> answered a request whose body could not be
  read`.

The event that ends the request (`response`, or `error` when the page did
not wait for it) says in `differs` how the request differs: the path of the
first difference, what it is now and what it was, as in `$.quantity is 5,
was 1`. Each value is cut to 80 characters, an object or array is named by
its type, and a body with no fields says `body differs`. What follows is up
to `tapes.requests`:

- `report`: the test passes or fails as usual, and its run lists in
  `nondeterminism`, once for each tape, `tape <path> answered a request it
  did not record`.
- `fail`: the test fails and names the request, as for a refused one.

A test meant to catch a wrong request says `tapes = { requests = "fail" }`,
in the table or an override. A snapshot's build follows the world of the
test its tape is named after, and a fork that of its test. Record mode
compares nothing, and `contract.check` compares by its own rules
([services.md](services.md)), whatever `tapes.requests` says.

### Overrides

`overrides` is a list of per-test changes (`WorldOverride`). Each applies to
the tests whose names match its `tests` glob, in the order listed, on top of
the table: a later value wins field by field, inside `tapes`, `clock` and
`device` too, `fixtures`, `headers` and `cookies` merge by name (a header's in any case), and `pass_through`, `polls` and `faults` replace the list. `network`,
`snapshots` and `redact` hold for the whole repository and cannot be
overridden.

### Services in the world

`slice` names the slice whose services run for real in a test
([`services.md`](services.md)). Every call to a service, from the client or
from another service, passes through the world as a client's request does:
a service in the slice answers it; any other is answered by a fixture or
the test's tape, or refused. A call a service makes to the outside world
is gated the same way, whatever other machine it names
([`services.md`](services.md), "Requests to the outside").

One fixture comes before a service in the slice: a directory (`dir`), for
the browser's requests that it can answer. An app opened at `http://cart/`
gets its page, its scripts and its deep links from the directory, and its
calls to `/api`, listed in `except`, reach the running service. Calls from
one service to another never go to a directory.

A test that replays what services answered runs without them, so its `slice`
does not say where its tape came from. `tapes.slice` does. The *recording
slice* of a test is `tapes.slice`, or else `slice`: record mode runs it for
the test, in place of `slice`, whether or not the session has a browser.
Replay runs `slice` as ever. A test of the client alone names no `slice` and
`tapes = { slice = "checkout" }`; a test of one service with its neighbours
taped names both. An override cannot clear a `slice` the table sets, so a
repository with tests of the client alone sets `tapes.slice` in the table,
and `slice` in the overrides of the tests that run services.

In record mode a service in the recording slice answers the calls made to
it, and each such exchange is written to the tape with its provenance. That
includes calls to services that are in `slice` too: replay does not use
those entries, and `contract.check` does. An exchange that a fixture or a
pass-through host of the test's world answers in replay is not written,
since the tape would never answer it. A call to a declared service that
the recording slice does not run is answered by a fixture, or is a tool
error; it never goes to the real network. A request a test sends in with
`http.send` is never taped, so a test that sends one names a `slice` that
runs its service.

Naming a slice that `[slices]` does not declare, in `slice` or
`tapes.slice`, is a tool error when the session starts, in replay as in
record mode.

### Faults

`faults` (`Fault`) declares what goes wrong, for every call it matches
(`FaultMatch`: a method and URL glob, and `from` to narrow it to calls made
by `browser` or one service):

- `latency`: the response is held and released `ms` later on the world's
  clock. While it is held it counts as a timer due at that time, not as a
  request in flight, so the app settles and a virtual clock reaches it when it
  moves, with `clock.advance`; no test waits on real time. A service without a probe
  keeps its own timeouts on real time, so one may fire first, as declared
  nondeterminism.
- `drop`: the call fails as a reset connection before it reaches the
  receiver, so a `POST` it drops never ran. `times` counts calls in one
  test; without it every matching call is dropped.
- `answer`: the call gets the `status` given here, with `headers` and at most
  one of `body` and `json`, or no body, before it reaches the receiver: a
  server that refuses, fails, or says anything else. A `POST` it answers
  never ran. `times` counts as for `drop`, so `times = 1` is a call that
  fails once and works when it is made again. A fixture stands in for what a
  test does not run; this also answers in place of a service it does run.
- `reorder`: matching responses are held until `window` of them are held
  or the world is otherwise settled, then released in an order drawn from
  the seed. A lone matching call is released when the world settles.
- `partition`: the two sides in `between` (`browser` or service names)
  cannot reach each other, and every call between them fails as
  unreachable before it reaches the receiver.

A fault begins once the slice is ready. Until then its services start as they
do without it, and use up none of its `times`. With `from_start = true` it
meets the calls they make as they start as well, such as a queue that refuses
the first time a service asks it for messages, or a rates service that is slow
to answer as its caller fills a cache. The clock stands still while the
services start, and a `reorder` lets go only of a full window. So a service
that is ready only after an answer that a `latency` holds, or a `reorder` short
of its window, or after a timer of its own, such as the wait before it tries a
dropped call again, never is. The session fails to start, and names the answers
that a fault held. Spul's own requests to see whether a service is `ready` meet no
fault.

Several faults can apply to one call, in list order: the first `partition`
or `drop` that applies ends it, wherever an `answer` is in the list.
Otherwise the first `answer` that applies answers it, each `latency` adds its
delay and a `reorder` then holds the response, whoever gave it. An `answer`
counts, and is listed for, only the calls it answers.

A call that a `drop`, a `partition` or an `answer` stops never gets to
"Answering a request": no fixture answers it, it uses up no entry of the
tape, and it is not refused when nothing else would have answered it. The
response an `answer` gives has no `answered_by`, as its fault says what gave
it.

A call that a page makes meets a fault only when the session runs services
behind the page. For a page's calls, a `reorder`, and a `latency` on a document
or on a call that neither a service nor an `answer` answers, are not
implemented yet: they are tool errors. A `latency` on something the page has to
have before it is loaded, such as a script in its HTML, keeps `app.open` from
settling. The question a browser asks by itself before a cross-origin request
(a preflight) meets no fault, as not every browser reports it. The faults of a
page's call are listed on its response or its error, and not on its request,
which can be written before the gate has decided.

A faulted call's network event lists every fault
applied to it (`FaultRef`: its kind and its index in the test's list). A
faulted call is never written to a tape. A fault is part of the world, so the
same seed and faults replay the same timeline.

### Redaction

`redact` (`Redact`) names values Spul replaces with `spul:redacted`
(`RedactedValue`) when it captures them, before a tape or a timeline body is
written:

- `headers`: header values by name, without regard to case, including
  `cookie` and `set-cookie` as a whole;
- `query`: URL query parameters by name, in every URL Spul writes;
- `fields`: fields of JSON and form-urlencoded bodies. A name with no dot
  matches that field anywhere in the body; a dotted path (`card.number`)
  matches from the root, crossing arrays item by item. A redacted value of
  any type becomes that string, so an app that replays it sees a string.

Other bodies (multipart, binary, plain text) and free-text log lines are
written as they are: keep secrets out of them, or declare the request with
a fixture. Replay and divergence compare a redacted value as its text, so a
tape stays usable. `fill` maps a redacted request header to an environment
variable whose value `contract.check` sends in its place when it replays a
request to a real service; a redacted header with no `fill` is left out of
the replayed request. `redact` holds for the whole repository.

Passwords need no setting. In what a request sends, a run never holds the
value of a JSON or form field whose name has `password`, `passwd`,
`passphrase`, `passcode` or `pwd` in it, without regard to case or to `-` and
`_`. A request that differs from its tape only in one is still told, without
the value. This is for runs alone: a tape, a promoted test and what a fork
repeats hold what `redact` leaves in them, since the app or a service gets
that again. Nor does it reach URLs, answers, what `spul record` keeps of a
WebDriver client, or the bodies that `redact` cannot read.

### Tape provenance

A tape entry answered by a service carries its provenance
(`TapeProvenance`): the service that answered it, the dependency hash the
build graph gave the code of the slice it was recorded in (every service
in it, since an answer can depend on each), and its `status`. When the hash
of the test's recording slice is no longer the entry's, the entry is stale,
whatever its `status`: Spul re-records the test's tape from a run of that
slice and writes its service entries as `provisional`, and the change shows
in the same pull request. A person accepting it in review sets `accepted`
and `accepted_by`. An entry with provenance whose test no longer names a
recording slice is stale too, and cannot be re-recorded until it does. An
entry without provenance is never stale.

A test can replay an entry before any of that happens. It passes or fails as
usual, and its run lists in `nondeterminism`, once for each tape, `tape
<path> is provisional` if it replayed a provisional entry, and `tape <path>
is stale` if it replayed a stale one. One tape can earn both.

### The device

`device` (`Device`) is what the app can tell of the machine and the person at
it. A field left out keeps the browser's own setting. Overrides replace it
field by field, and `permissions` name by name.

| Field | Means |
| --- | --- |
| `locale`, `timezone`, `viewport` | As the browser reports them, in script and in what it asks servers. |
| `color_scheme` | `light` or `dark`. |
| `reduced_motion` | Whether the person prefers less motion. |
| `user_agent` | What the browser says it is. |
| `touch` | A touch screen. A `tap` is then a finger's; `hover` and `scroll` stay the mouse's. |
| `location` | Where the device is. |
| `permissions` | What the person answers when the app asks, by name. |

A setting that the browser cannot be given is a `not_implemented` tool error
when the session starts, never a run without it: Firefox has no command for
`touch` and `reduced_motion` yet.

Permissions are of an origin. Those given hold for the origin of each address
that `app.open` opens, from before its page loads, and for that of a component's
page ([`components.md`](components.md)). A page asks for some of them,
such as the location, only on an origin that the browser trusts: `https` and
`localhost`. In a world with a `location` or `permissions` the browser also
trusts each service that `[services]` declares at its own name, whether it runs
or a tape or a fixture answers for it, as it has `https` once it is deployed.
A component's page is trusted too.

### Headers

`headers` are for what a proxy in front of a deployed app adds to its requests,
such as the tenant or the person it has signed in. The services in the slice
get them with each request of the browser, and so does the origin of the
session's first `app.open`, where it reaches the network. No other host does,
and neither do calls between services. The page cannot tell: they are added once
the browser has sent the request, so they cause no preflight.

A world that is `open` and names no `slice` has no gate to add them, and a
session in it that has `headers` does not start: a `not_implemented` tool error.

### Cookies

`cookies` are for what a browser that was here before still has, such as the
person's choice on a consent banner or a flag. The browser has them before the
first page loads, for the host of the session's first `app.open` of an `http` or
`https` address (or of the page of its first component), on every port and
path, and not for its subdomains. They go with the browser session,
scripts can read them, and at an `https` address they are `secure`, which a name
that starts with `__Host-` or `__Secure-` needs. After that they are the app's to
change: a later `app.open` does not bring them back. One takes the place of a
snapshot's cookie of the same name, host and path.

State that takes signing in belongs in a snapshot, whose setup function does
that through the app.

A cookie's `Expires`, in a service's answer or set by the page's scripts, is a time
on the session's clock, as the code that wrote it read that clock. The browser
judges it by the machine's, so on a virtual clock Spul gives the browser the
time the cookie has left as `Max-Age`, which takes the place of `Expires`. One
that is over on the session's clock is removed, and a cookie with a `Max-Age`
of its own is left as it is. A tape holds a service's cookie with that
`Max-Age`. A service with no probe keeps real time, so its cookies are left as
they are.

### Snapshots

`snapshots` names each snapshot and its setup function: a module path
relative to `spul.toml`, then optionally `#` and an export name (the
default export when absent). The setup function builds the browser state
(cookies, storage and IndexedDB) from an empty user context. The build graph
hashes the module and what it imports, and the snapshot's id is derived from
that hash, so a changed setup function re-runs exactly the tests that start
from it.

A snapshot's key (`SnapshotKey` in `protocol.schema.json`) is its name, its
`setup` as written in `[world]`, and `inputs`. The device, the clock and
the seed can each change what the setup function stores, so `inputs` folds
them into the dependency hash the build graph gives the setup module: it is
`sha256:` and the hex SHA-256 of these lines, joined by `\n`:

```
spul.snapshot-inputs.v1
setup=<the setup module's dependency hash>
locale=<device.locale, or empty>
timezone=<device.timezone, or empty>
viewport=<width>x<height>@<device_pixel_ratio>   (no @ part without a ratio; empty without a viewport)
color_scheme=<device.color_scheme>              (this line and the next seven only where given)
reduced_motion=<device.reduced_motion>
user_agent=<device.user_agent>
touch=<device.touch>
location=<latitude>,<longitude>,<accuracy>      (accuracy 1 by default)
permission=<name>:<answer>                      (one line per permission, by name)
header=<name in lower case>:<value>             (one line per header of the world, by name)
cookie=<name>=<value>                           (one line per cookie of the world, by name)
clock=<clock.mode>@<clock.start>+<clock.soon_ms>
                                                (defaults applied: virtual@2000-01-01T00:00:00Z+300)
seed=<seed>                                     (0 by default)
```

Numbers are written in their shortest form (`2`, `1.5`). With setup hash
`sha256:abab…ab` (`ab` 32 times) and nothing else declared, `inputs` is
`sha256:24001651b8ec4f10c819a99a2b48932c0e6c89ade65b2341287845bb57db7115`;
with locale `en-GB`, time zone `Europe/London`, viewport 1280 by 720 at
ratio 1.5, clock `virtual` from `2026-01-01T09:00:00Z` and seed 1234 it is
`sha256:707ce5bedc6907ccf5bcbf2e33050c5205547b6e5a50716107111ef5c98038a2`, and
with `clock.soon_ms` 0 besides,
`sha256:a62e133b3164162923a61aaa0d1004eed17ef20c343ed397d7f0274533614e30`.
`world::snapshot_inputs` in Rust and `snapshotInputs` in `client/ts`
compute it.

With nothing declared but a device whose `color_scheme` is `dark`,
`reduced_motion` and `touch` are true, `user_agent` is `Spul/1.0`, `location` is
51.5, -0.12 and `permissions` grants `geolocation` and denies `camera`, and the
header `X-Tenant: acme`, it is
`sha256:d9753b7bd9dea50be6b91bf1932259ea882085551e06162f1e393549be54210c`.

With nothing declared but the cookies `consent`, which is `all`, and `Flag`,
which is `a=1, b`, it is
`sha256:c0e5ed61000357c9f9087f0129c9b4b4aa5190d2275030676223fe94d93b3068`.

The snapshot's id hashes the key in turn.
Its id is `sha256:` and the hex SHA-256 of the UTF-8 text

```
spul.snapshot.v1\n<name>\n<setup>\n<inputs>
```

with no newline at the end. For example, the key
`{"name": "two-runs-one-failed", "setup": "e2e/snapshots/runs.ts#twoRunsOneFailed", "inputs": "sha256:abab…ab"}`
(`ab` 32 times) has the id
`sha256:9dc12e71cacab0c1104acfedeb8bad258803e6f9ce565b97efeacf4b75133d6d`.
`snapshot.save` stores the session's browser state under that id;
`snapshot.restore` puts it back into a fresh user context before the app
opens: cookies through BiDi storage, then each origin's local storage,
session storage and IndexedDB through a script run in the test's own tab
at that origin, on a page Spul answers itself so no app code runs.
Session storage belongs to a tab, so writing it in the test's tab makes it
the app's. A cookie keeps the time it had left when the snapshot was saved
(`expires_in`, in whole seconds), so a snapshot restored a year later still
has its cookies, each for the time it had left. The browser counts that time on
the machine's own clock, so how fast the setup function ran shows in it. For
the same setup to save the same state, it is rounded: to the nearest ten
seconds from one minute up, and to the nearest minute from ten minutes up.
`snapshot.restore` answers
`not_found` (next: `snapshot.save`) for an id nothing has saved.

### Snapshots of a slice

When the slice a test's world names runs services, its snapshot holds the
slice's databases beside the browser state, so it can be a sign-in, or an
order already placed, that the server knows about too:

```toml
[world.snapshots.signed-in]
setup = "tests/signed-in.ts#signIn"
check = "tests/signed-in.ts#stillSignedIn"
```

In record mode the slice is the recording slice. In replay, services that
only the tape answers for have no databases to hold.

**What it holds.** Every database of the slice, whole, with no list to keep:
one left out would start each test with half of what the setup function did.
For Redis that is each key with the time it had left. It does not hold what a
service keeps in its memory or writes to files, since a service is a new
process in each session. An app that keeps its sign-ins in memory therefore
cannot start signed in, and `check` is how that is found out.

**Saving.** The setup function runs in a session whose services are up, on
databases fresh from their migrations and seed, so it builds server state
through the app as a user would. `snapshot.save` takes the browser state,
stops the services, and keeps what each database server held. That session can
then only be ended: another call that needs its app fails with
`invalid_params`.

**Starting from it.** `session.new` starts each database server with a copy
of what was kept, then the services, then puts the browser state back. Databases
are never replaced under running services, which would meet
closed connections and hold on to what they had read. So no service can tell
such a start from any other, and `DATABASE_URL` is what it always is for the
session. The session's clock starts where the setup function's stopped, as the
times in the databases and in the services' tokens are on that clock.
For the same reason `snapshot.restore` in a session that runs services
answers `not_implemented`, unless the session started from that snapshot, as a
fork of its run does: then it puts the browser state back.

**Its key** folds into the inputs above what else decides what it holds: the
slice, by the dependency hash the build graph gives it (the code and the
settings of its services, and its databases with their migrations and seeds), and
whether a browser drives the session. A browserless session, which has no
browser state, has snapshots of its own. The hash of the `check` function's module folds
in too, in any world. `inputs` is then `sha256:` and the hex SHA-256 of these
lines, joined by `\n`:

```
spul.snapshot-start.v1
inputs=<the snapshot's inputs, as above>
slice=<the slice's dependency hash, or empty>
client=<browser or none>
check=<the check module's dependency hash, or empty>
```

With neither a slice nor a check, the inputs are not folded. With the first
inputs example above, slice `sha256:abab…ab` and a browser it is
`sha256:65443450e1567bacab5a5ee433b61f86b0e48230338eb13948f5447bc3c5f31f`; for a
browserless session, with check `sha256:cdcd…cd` besides,
`sha256:dec178aa1b32e4a565f0d4cd3b65045c00b04ca4478c7ae781f96aac5dfcab77`; and
with that check, a browser and no slice
`sha256:776f4d7018a942846206406dca769ce94c48a9fd35e5dac7cd015f798d419564`.
`world::snapshot_start_inputs` in Rust and `snapshotStartInputs` in
`client/ts` compute it.

**How long it lasts.** A snapshot with databases lasts as long as the daemon
that saved it, which is one `spul test` or one `spul watch`, and is never
written where a later run finds it. That daemon keeps the twenty that were
asked for last, and builds another again when a test needs it. So forking a run that started from
one works while that daemon has it, and answers `not_found` afterwards.

### Starting a test from a snapshot

The `[world]` table's `snapshot`, after the test's overrides, names the
snapshot a session's test starts from. `session.new` computes its key from
the build graph, restores it when it has been saved, and says which in its
result (`SessionSnapshot`). When it has not been saved, that session only
builds it: its run is not recorded as a run of the test, so it is never a
baseline. The client builds the state with the setup function in that
session, saves it with `snapshot.save` and that key, ends the session and
starts a new one for the test, which is restored from it.

A snapshot's `check`, written as `setup` is, names a function that looks at
the app as a test would find it, such as one that opens the orders page and
asserts that its heading is visible. Once in each daemon, before any test
starts from the snapshot, `session.new` answers with `restored` true and
`check`: the session is restored, and only for the check, so its run is not
recorded as a run of the test. The client calls the function, says how it went
with `snapshot.report`, ends the session and starts a new one for the test.
If the check throws, the client gives `failed`, the reason in one line, and the
snapshot is not kept. The client reports a setup function that throws the same
way.

Tests that start side by side from one snapshot build it once. While a session
builds or checks it, `session.new` for another test that starts from it
waits, without taking the place of a session that could run.

- When it is saved, and its check passed, they all start from it.
- When `snapshot.report` says it failed, each `session.new` that was waiting
  fails with `not_found` and that reason. That is the app's failure, not
  Spul's. One that comes later builds the snapshot again.
- When that session ends with neither, the next one that waits takes over its
  work.

What `snapshot.report` says counts once its session has ended. A session has
five minutes to build or check a snapshot that others wait for. After that one of
them takes over its work, as a client that was killed never ends its session.

A run that starts from a snapshot records it on the action stream when the
restore finishes, before the app opens: `SnapshotRestoredBody` in
[`timeline.schema.json`](timeline.schema.json), `{"source": "spul",
"event": "snapshot.restored"}` with the snapshot's name and id, `state`
(the blob holding its `SnapshotState`) and that blob's size in `bytes`. When
the session's databases started from it too, `databases` names them.

## Changing it

The `[world]` table, the tape format and the event bodies change only in a
contract pull request, with the schema, the Rust types in
`crates/spul-protocol` and the TypeScript types in `client/ts` together.
