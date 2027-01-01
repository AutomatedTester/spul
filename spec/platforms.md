# Platforms

Spul drives web apps in a browser today. This file sets the parts of the
contract that would otherwise take the shape of the web, so native apps on
Android and iOS can come later without changing them. The shapes are in
[`protocol.schema.json`](protocol.schema.json) and
[`timeline.schema.json`](timeline.schema.json); the names below are their
`$defs`.

## The platform is a fact

`session.new` reports where the session's app runs in `platform`
(`Platform`). Clients read it; they do not choose it there. The world
chooses it, through its browser or device.

| Field | Meaning |
| --- | --- |
| `name` | `web` (in a browser), `android` or `ios` (natively, on a device or emulator) |
| `browser` | for `web` only: the browser, such as `chrome` or `firefox` |
| `version` | the browser's version for `web`, the operating system's otherwise |
| `form` | `desktop`, `tablet` or `phone`: the device's, or on web the world's viewport width (phone below 600 CSS pixels, tablet below 1024, desktop otherwise) |

A daemon that does not report `platform` runs web apps. A test that only
makes sense on one platform reads `Session.platform` in `client/ts` and
reports a skip; it never branches its steps on it.

Each run records its platform (`Run.platform`), and divergence takes a
baseline only from runs on the same platform and in the same browser
([diverge.md](diverge.md)).
Snapshots are web only for now; their inputs will gain the platform when
a native platform can save one.

## One tree, many owners

The semantic tree has the same nodes on every platform: roles, names,
states, actions and bounds. A node's `owner` (`Owner`) says which layer
drew its subtree. Absent means the parent's owner, and `page` at the root.

| Owner | Draws |
| --- | --- |
| `page` | a web page's DOM, in a browser |
| `app` | a native app's own views |
| `web_view` | a web page embedded in a native app, read through the page inside it |
| `system` | the operating system's UI over the app: permission dialogs, the keyboard, notifications |
| `host` | what surrounds the app and is not the app's, such as the browser's own dialogs |

Locators ignore owners: an element is found by role and name, whoever drew
it, so a test of a sign-in form passes whether the form is native or in a
web view. A change of owner is a change of node: the tree diff removes the
node and adds it again. Roles come from the platform's accessibility tree,
mapped to ARIA roles where the platform has no ARIA (an Android `Button`
and an iOS button trait are both `button`).

## Lifecycle events

Some things happen to an app that the app does not do itself: it goes to
the background, the platform ends it, a link or a push message arrives,
a person presses the back button of the browser or the phone.
`app.lifecycle` (`AppLifecycleParams`) makes one happen, then answers
once the app has settled, like `act.perform`. It is an `app` method
because it acts on the app, beside `app.open`; the client calls it as
`session.lifecycle(...)`.

| Event | Web | Android and iOS |
| --- | --- | --- |
| `background` | the page becomes hidden | the app leaves the screen |
| `foreground` | the page becomes visible; after `terminate`, its URL opens again in the same user context | the app comes back, or starts again after `terminate` |
| `terminate` | the browsing context is closed | the platform ends the app's process |
| `open_link` (`url`) | the page navigates to `url` | the platform opens `url` as a deep link |
| `push` (`payload`) | the service worker gets a `push` event | the app gets a push message |
| `install_over` | none | the app is updated in place to the build under test, keeping its data |
| `back` | one step back in the tab's history, as with the browser's button | Android: the system's back button or gesture; iOS: none |
| `forward` | one step forward in the tab's history | none |
| `reload` | the page is loaded again, as with the browser's button | none |
| `close_tab` | the tab the app opened last is closed | none |
| `offline` | the browser has no network: `navigator.onLine` is false, and the page gets an `offline` event | the app has no network, as in airplane mode |
| `online` | the network is back, and the page gets an `online` event | the network is back |

`url` goes with `open_link` and `payload` with `push`, and with nothing
else. The payload is delivered as its JSON text, so `event.data.json()`
returns it on web; native drivers put it in the platform's data fields.

`back` and `forward` are for the buttons outside the app. A "Back" link that
the app shows is found and tapped like any other. On web they are WebDriver
BiDi's `browsingContext.traverseHistory`, whether the step stays in the page,
as in a single-page app, moves only a frame, or shows another page. The app
may refuse to go, as a person's own press can be refused: the call then
succeeds, and the page is where it was.

On web, with no step to go to in that direction, the call fails with
`not_actionable`, as the app's failure: a test that goes back expects the app
to have left a step there. Nothing the tab showed before the app's first page
is a step, also when `foreground` has started the app again. The browser
counts its empty first page as one and goes to it without an error, so Spul
has to know that edge itself. Where the app's first page is the one it would
have to come back to, from another origin and out of the back-forward cache,
the step Spul takes to find the edge can load that page again. On Android `back` always does something: on the
first screen the app leaves the screen.

`reload` loads the page there is again, at the address it has now. What the page
kept in memory is gone, and what it stored is still there. On web it is
WebDriver BiDi's `browsingContext.reload`. Before the app has opened a page it
fails with `not_actionable`.

Between `offline` and `online` each request that the app starts fails, also
one that a fixture, a tape or a service of the slice would have answered, and
none of those is used up. A page's service worker still answers from what it
kept, as that needs no network. Where a browser does not take the network from
service workers and shared workers, theirs still goes out: `docs/limits.md` says
which do not. What was open before stays open: neither
browser ends a stream or a WebSocket. Only the app is offline: the services
of the slice, and `http.send`, are not. A session starts online. Before
`app.open` there is no page to tell, and both fail with `not_actionable`.

An event the platform has none of fails with `invalid_params`, whose
`choices` list the events it has. An event the platform has but Spul
cannot send there yet fails with `not_implemented`, a tool error, never
the app's failure. WebDriver BiDi has no command for page visibility or
push today, so on web Spul sends `background` and `foreground` by
switching the active browsing context, and `push` only where the browser
offers a way to deliver one; elsewhere they fail with `not_implemented`.

### Tabs

A person who follows a link into a new tab looks at the new tab, and Spul does
too. On web a session has one tab in front:

- A tab or window that a page of the session opens comes to the front once the
  action, the lifecycle event or the `clock.advance` that led to it has settled.
  Spul then settles the new tab's page, and the action's tree is that page's. One
  that opens later comes to the front as the next call that looks at the app
  begins. Of several that open at once, the one opened last does, and the others
  stay behind for good.
- `close_tab` closes the tab in front, and the one it was opened from is in front
  again, as it was left. When the app closes the tab itself, as a sign-in window
  does, the same happens, and the action settles on the page that is there then.
  A `close_tab` that comes just after finds its tab closed, and closes no other.
- The app's first tab stays open: `close_tab` there fails with `not_actionable`,
  as the app's failure, since a test that closes a tab expects the app to have
  opened one.
- `tree.get`, `act.perform`, `assert.state`, `back`, `forward` and `app.open` are
  for the tab in front. Those behind it stay open, on the same clock and in the
  same world. A page that loads while the clock moves is moved up to it before it
  is looked at. There is no event to bring one of them to the front.

### Settling, the clock and the timeline

Spul records each event on the action stream before the app reacts
(`LifecycleBody`: `source: "spul"`, `event: "lifecycle"`, `kind`), with
the next action id as its `cause`, so the app's reaction is traced to it
([services.md](services.md)) and divergence sees it as an input like any
action. Replay and `session.fork` send it again at the same point, and
`session.promote` writes it as a `session.lifecycle(...)` step.

The top-level document's probe marks the event with a `lifecycle` busy
([probe.md](probe.md)), and Spul settles on the idle after it. An event can
bring another page, as `reload` does, and `open_link`, `back`, `forward` and
`close_tab` unless they stay in the one there is. When that takes the mark away, Spul settles on the page
that is there then, as after `app.open`. A push runs in a service worker,
which has no probe: Spul answers once the worker's handler has finished and
the page is idle. While the page is hidden the virtual clock stands still as at any other time,
but for the page's soon timers ("Due soon" there).

After `terminate` the app has no tree: `app.lifecycle` returns the last
tree version, and `tree.get`, `act.perform`, `back`, `forward`, `reload` and `close_tab` fail with
`not_actionable` until `foreground` starts the app again.

A `back`, `forward` or `close_tab` that failed stays on the action stream, where nothing
follows from it. `session.fork` sends it again and goes on whether or not it
fails again, as it does with a `component.mount`. `session.promote` leaves it
out: it changed nothing.

## Changing it

A new platform, owner or lifecycle event is a contract change: the
schema, the Rust types in `crates/spul-protocol` and the TypeScript types
in `client/ts` change together, and tests check that their lists match.
