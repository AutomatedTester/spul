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
baseline only from runs on the same platform ([diverge.md](diverge.md)).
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
the background, the platform ends it, a link or a push message arrives.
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

`url` goes with `open_link` and `payload` with `push`, and with nothing
else. The payload is delivered as its JSON text, so `event.data.json()`
returns it on web; native drivers put it in the platform's data fields.

An event the platform has none of fails with `invalid_params`, whose
`choices` list the events it has. An event the platform has but Spul
cannot send there yet fails with `not_implemented`, a tool error, never
the app's failure. WebDriver BiDi has no command for page visibility or
push today, so on web Spul sends `background` and `foreground` by
switching the active browsing context, and `push` only where the browser
offers a way to deliver one; elsewhere they fail with `not_implemented`.

### Settling, the clock and the timeline

Spul records each event on the action stream before the app reacts
(`LifecycleBody`: `source: "spul"`, `event: "lifecycle"`, `kind`), with
the next action id as its `cause`, so the app's reaction is traced to it
([services.md](services.md)) and divergence sees it as an input like any
action. Replay and `session.fork` send it again at the same point, and
`session.promote` writes it as a `session.lifecycle(...)` step.

The top-level document's probe marks the event with a `lifecycle` busy
([probe.md](probe.md)), and Spul settles on the idle after it. A push
runs in a service worker, which has no probe: Spul answers once the
worker's handler has finished and the page is idle. While
the page is hidden the virtual clock stands still as at any other time,
but for the page's soon timers ("Due soon" there).

After `terminate` the app has no tree: `app.lifecycle` returns the last
tree version, and `tree.get` and `act.perform` fail with `not_actionable`
until `foreground` starts the app again.

## Changing it

A new platform, owner or lifecycle event is a contract change: the
schema, the Rust types in `crates/spul-protocol` and the TypeScript types
in `client/ts` change together, and tests check that their lists match.
