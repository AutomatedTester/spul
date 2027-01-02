# The probe contract

The probe is the script Spul runs inside the app under test. In a web page
it builds the semantic tree (`probe/web/src/tree.ts`) and reports when the
page is idle (`probe/web/src/idle.ts`). This file fixes how the daemon and
the probe reach each other over WebDriver BiDi. The message shapes are in
[`protocol.schema.json`](protocol.schema.json); the names below are its
`$defs`.

## Installing: the preload function

The daemon installs each probe with `script.addPreloadScript`, so it runs
before any page script on every load.

- The script is a JavaScript function declaration, such as
  `(send) => { ... }`, not a bare script.
- It is called with exactly one argument, `send`: a BiDi channel value on
  the channel `spul.probe` (`ProbeChannel`).
- Calling `send(message)` with a `ProbeMessage` delivers it to the daemon
  as a `script.message` event on that channel. The daemon reads it without
  a depth limit, so a message may nest as deeply as the tree does.
- A probe in a child frame shares the channel with the top-level page. A
  probe that sends something the daemon must not confuse with the page's,
  such as a tree diff, sends it only from the top-level document.
- A browser that puts a page aside in its back-forward cache drops the
  page's channels, and shows the page again without running preload scripts.
  The daemon then gives the page a new channel. What the page sends between
  being put aside and getting it is kept and sent on the new channel, in
  order; a probe goes on calling the `send` it was given.

## Calling: `globalThis.__spulProbe`

Every probe in a page shares one hook object, `globalThis.__spulProbe`
(`ProbeGlobal`):

```js
globalThis.__spulProbe = {
  handlers: { /* command type -> (command) => reply */ },
  call(command) { /* dispatches on command.type */ },
  version: 1, // only while the tree probe is installed
  frames: [ /* windows of the last snapshot's frames */ ],
};
```

- A probe creates the object if it is missing and adds its own handlers to
  `handlers`. It never replaces the object or another probe's handlers.
- `version`, when the tree probe is installed, is the version of the
  latest tree it built or diffed to. Other probes, such as the idle probe,
  read it to report `idle` at the right version. Only the tree probe
  writes it. Its first tree is version 1; with no tree probe installed,
  an idle probe reports version 0.
- `call(command)` takes a `ProbeCommand`, looks up
  `handlers[command.type]` and returns what the handler returns. It throws
  when there is no handler for that type.
- The daemon calls it with `script.callFunction`, passing the command as
  JSON text and awaiting the result, so a handler may return a value or a
  promise of one.
- The reply must survive `JSON.stringify`. `undefined` is read as `null`.
  Each command has one reply shape:

  | Command | Reply |
  | --- | --- |
  | `snapshot` | `ProbeSnapshot`: `{ version, root, frames }`, see "Frames" |
  | `hitTest` | `ProbeHitTest`: a node id, or `null` |
  | `wheel` | `ProbeWheel`: `{ x, y, dx, dy }`, or `null` |
  | `choose` | `ProbeChoice`: `{ keys, marks }`, or `null` |
  | `chosen` | `true` or `false` |
  | `fill` | `ProbeFilling`: `{ keys }`, `{ takes }` or `{}`, or `null` |
  | `filled` | `true` or `false` |
  | `drag.held` | `null` |
  | `drag.released` | `null` |
  | `drag.ended` | `true` or `false` |
  | `register` | `null` |
  | `mark` | `null` |
  | `clock.advance` | `ProbeClockState`: `{ now_ms, fired, pending, next_due_ms }` |
  | `clock.set` | `ProbeClockState` |
  | `clock.now` | `ProbeClockState` |
  | `navigation.ended` | `null` |
  | `tab.opened` | `null` |
  | `import.started` | `null` |
  | `import.ended` | `null` |
  | `answer.taken` | `true`, `false` or `null` |

  `hitTest`'s `x` and `y` are viewport CSS pixels, the same space as a
  `Node`'s `bounds`. `register` declares app work: periodic work is never
  waited for. The hook has no command that ends work, so non-periodic
  work registered through it keeps the page busy until the page unloads;
  the daemon sends `register` only for periodic work. Non-periodic work is
  declared by the app in the page, where it gets a function that ends it.

- `wheel` asks how to bring the middle of `node` into view if a panel, not the
  page, cuts it off. A panel is an element that a person can scroll
  (`overflow` `auto` or `scroll`, with more in it than it shows). The reply is
  the next turn of the wheel: at `x` and `y`, viewport CSS pixels, by `dx` and
  `dy`, CSS pixels to the right and down. If the panel is itself out of view, or
  shows too little to fit the node, the turn brings more of the panel into view
  first, so the point need not be over the panel. The probe scrolls nothing
  itself: the daemon turns the browser's own wheel and asks again. It stops once
  it can act on the node, once a turn moved nothing, or after a number of turns
  of its choice, as a page can keep the wheel to itself.

  `bounds`, if given, is the part of the node to bring into view, in viewport
  CSS pixels. The daemon gives it for a frame, as only it knows what in the
  frame matters: a frame can be larger than the panel it is in.

  The reply is `null` if no panel cuts off the node's middle, if one does and
  cannot be reached (something covers it, say), or if there is no such node any
  more. So `null` does not say that the node is in view: the daemon looks.

  A node that a person can scroll a panel to is not `hidden` in the tree, as one
  further down the page is not. A node is, if less than a pixel of it can ever
  show: `overflow: hidden` cuts it off, it lies outside what its panel scrolls
  over, or its panel is collapsed or cut off for good itself.

- `choose` and `chosen` choose an option of a `<select>`, with input that the
  browser itself sends the page, so that its events are trusted
  (`isTrusted`). The daemon clicks the `<select>`, which opens its list. The
  page may fill the list again as it hears of that, so the daemon waits until
  the page has settled and looks the option up in the tree it has then.
  `choose` gets the `<select>` ready for the keys that take it to the option
  `node`, and replies with those. The daemon presses them.

  Which keys they are depends on the browser. Where keys of WebDriver's reach
  the open list, they are those that go to the option, and Enter. The page hears
  of the choice and not of the way there, unless it styles the list itself
  (`appearance: base-select`): then it hears each key. Keys do not reach a list
  that the browser draws in Firefox, nor in Chrome on macOS. There the probe
  shuts the list and replies with the one key that goes on to the option from
  right before it. The `<select>` stands there only once the page has heard of
  that key, and the page hears one `input` and `change`. It must not hear that
  the probe moved the focus to shut the list.

  `marks` says how many inputs the probe marks: each of the keys that the page
  hears, and the choice, as the browser says that it is made and before the page
  hears of it. An option that is chosen already is no choice, and with no marks
  the daemon asks for one. `choose` replies `null`, and has done nothing, if the
  page has no such option any more or a person could not choose it: it is
  disabled or hidden.

  `chosen` ends that, once the keys are pressed or if they will not be. It shuts
  the list if it is open, and replies whether the option was chosen. If it was
  not, the `<select>` is as it was before, unless the page has heard of another
  choice: that one stays.

- `fill` and `filled` set a field that the browser gives parts of its own, such
  as the day, month and year of a date input. A text typed as it is would leave
  it empty. The daemon presses the field, asks `fill` for the keys once the page
  has settled, and presses those. They go through the parts one by one: they
  empty each, and then type the year first, as a day can need its month and year.
  So all that the page hears is trusted, and it hears of dates on the way, as it
  does when a person types one. The daemon presses the last key by itself: a page
  that leaves before it has left with another date, as 3 is on the way to 31.

  The keys go to what has the focus, so that is what `fill` asks about. If it is
  no such field, but `node` is one, no keys can set it. A picker that the page
  opened would take the keys, so the probe shuts it, as it does a list.

  The browser shows the parts in the order of its own language. The daemon gives
  that as `locale`, because `navigator.language` is what the test's device says.
  An order that the probe gets wrong gives another date: `filled` compares, and
  the daemon then says that it could not set the field.

  A slider (`<input type=range>`) is set the same way, by the fewest keys: Home,
  End, a page up or down, and the arrows. The press before them moves it to its
  middle, and the page hears of each value on the way.

- `drag.held`, `drag.released` and `drag.ended` follow a drag. The daemon
  presses the mouse button over an element, moves the mouse to another and
  releases it there, and lets the page settle after each step, so that the
  page can lift the element and make room for it. A page hears nothing it
  could be marked by as the mouse moves, and one whose button is down is busy
  until it is up. So after the press and after each move the daemon sends
  `drag.held`: the probe marks an input, and no longer counts the button that is
  down as work.

  A page moves the element itself, or leaves that to the browser
  (`draggable`). Then the page hears `dragstart`, and no more of the mouse until
  `drop` and `dragend`, which can come after the button is up. After the release
  the daemon sends `drag.released`: the probe marks an input, and keeps the page
  busy with `drag` until the `dragend` of a `dragstart` that the page did not
  cancel, for no more than a second of real time. The element may have left the
  page by then, so the probe listens on the element itself.

  `drag.ended` then replies whether that drag is over: `true` if there was none,
  or if a `drop` or its `dragend` came. `false` says that the browser never let
  go, which is a tool error.

- `navigation.ended` tells the top-level document that its navigation to
  `url` is over and brought no new page (see "Leaving the page").

- `tab.opened` tells the top-level document that the daemon knows of a tab it
  has opened (see "Opening a tab").

- `import.started` tells a document that the browser reported a request of
  its own for `url`, code that it asked for after its HTML: a script, a
  style sheet or a preload. `called` says that the browser reported a call to
  `import()`. Chrome does. Firefox cannot tell one from what a module needs,
  so there it is true only for the first module asked for since the page was
  last idle. The probe reports the page busy with
  `import GET <url>` before it replies. The daemon takes no `idle` for the
  page's last word while one is unanswered.
- `import.ended` tells it that this request is over. `loaded` says that it
  brought the code. The page then stays busy until that code has run (see
  "Code on demand").

- `answer.taken` asks a document what becomes of a `fetch`, an
  `XMLHttpRequest` or a script element of its own, by the request's method and
  absolute URL (the first URL, if it is redirected). The probe compares URLs without their
  fragments, and methods in upper case. It replies once it can tell (see
  "Answers the page takes").

- A missing hook, a missing handler, a thrown error or a rejected promise
  is a tool error, never a pass or a fail,
  except for `answer.taken`.

## Frames

A frame shows a page inside the page, from the app or from another site, as a
payment form does. A person sees one page, so the daemon makes one tree:

- Every document has a tree probe, a frame's too. Only the top-level one says
  when its tree changes (`tree.diff`). A frame's builds its tree when it is
  asked for it.
- `snapshot` replies with `frames` (`ProbeFrame`): the node of each frame in
  the document's tree, and where the frame shows its page. `left` and `top` are
  inside its border and padding, in viewport CSS pixels of the document that
  holds it, and `scale` is how large one of the frame's own pixels is there. A
  frame has a node of its own even if it has no name and its role says that it
  is of no meaning; one that is not rendered has none and is left out.
- `frames` on the hook has the windows of those frames, in the same order. The
  daemon asks for both in one call. A window goes over WebDriver BiDi as its
  browsing context, whatever site it is from, so the daemon knows which one to
  ask next.
- The daemon puts the frame's tree under the frame's node: a node with the role
  `document` and the `owner` `page`, whose box is the frame's viewport. Boxes
  become those of the top-level viewport, and ids are made different from those
  of other documents. What is in a frame that is `hidden` is `hidden`, and
  nothing in a frame without the focus is `focused`.
- `version` of the whole tree grows when any document's part of it does.
- A command that names a node (`choose`) goes to the document that has it, with
  the id it has there. So does `chosen` after it. The daemon sends `hitTest` to
  the top-level document, and if a frame is there, to that frame with the point
  in its own viewport.
- A frame whose document has no probe (an error page or a PDF, say), or goes
  while it is asked, is a node with nothing under it.
- A frame whose document has a probe that fails, or that does not answer in
  time, has the state `unread` and nothing under it. A locator that matches
  nothing in a tree with such a frame is a tool error, not `not_found`: what it
  names may be there.
- An action waits for its target to hold still, and so for the documents around
  it, whose `version`s must stay as they are. Another frame may change all the
  time, as an advert does.

A locator looks through frames as it does through anything else: `within` the
`iframe` of a name is one way to say which one. The role `document` alone
matches the page and each frame's page, so it needs the page's title as its name
once there is a frame.

## Busy reasons

A `busy` message lists why the page is not settled. Most reasons are free
text for people to read, such as `fetch GET /api/cart`. Six have a fixed
meaning (`ProbeBusyReason`), and the daemon's settling depends on them:

- `load`: the probe is fresh and its page has not fired `load`. The first
  message a fresh probe sends is exactly `{"type": "busy", "reasons":
  ["load"]}`, even on a page that has already loaded, so the daemon can
  tell the new page's signals from the old page's. Later `busy` messages
  may list `load` among other reasons until the load event. A top-level
  page shown again from the back-forward cache sends the same message when
  it is shown, after anything it kept (see "Installing"), as the daemon has
  to tell its signals from the last page's too.
- `input`: the probe has seen an input that the page has not finished
  handling. Each committing input (`pointerdown`, `keydown`, `wheel`)
  produces exactly one `busy` whose only reason is `input`, sent at once,
  before the page's own handlers run. The daemon counts these against the
  inputs it sent.
- `timer`: a timer is due at or before the clock's position and has not
  finished running. Under a virtual clock this holds only while
  `clock.advance` runs what fell due; under a real clock it covers a timer
  the event loop has not reached yet. Idle's last condition is that no
  timer is due.
- `clock`: the daemon has just called `clock.advance` in the top-level
  document. Each such call that does not fail produces exactly one `busy`
  whose only reason is `clock`, sent at once, before anything that fell
  due runs, and whether or not anything did (`to_ms` may equal the
  clock's position). The daemon settles on the idle after it, as it does
  after an input's mark. No other signal uses this reason, so a due-now
  timer's `timer` busy cannot be taken for the clock's move. Only the
  top-level document sends it: a frame's advance reports only what it
  then has pending, which reaches the daemon as a `frame …` reason. The
  daemon advances every frame before the top-level document, and settles
  after that.
- `lifecycle`: the daemon has just sent the app a lifecycle event
  (`app.lifecycle`, [platforms.md](platforms.md)). Each one produces
  exactly one `busy` whose only reason is `lifecycle`, sent by the
  top-level document's probe when it sees the event (`visibilitychange`,
  `pageshow` after a reload, or the navigation a link starts), before
  the page's own handlers run. For `back` and `forward` the page may be told
  nothing, when a frame moves or the app refuses to go, so the daemon has
  the probe send it (`mark` with that `reason`) once the browser has
  answered. The daemon settles on
  the idle after it, as it does after an input's mark. A page that is shown
  in place of the marked one sends `load`, and the daemon settles on that:
  its marked page need not have sent its `busy`. A push
  runs in a service worker, which has no probe; platforms.md says how Spul settles after one.
- `hydration`: the document came from a server, and the framework that will
  take over its markup has not done so yet (see "Hydration").

A page is busy with `read <method> <url>` while it waits for the body of a
`fetch`'s answer. If it reads the body as a stream, it is busy only while it
waits for the next part, and no longer once the stream has sent nothing for two
seconds or has gone on for five. With `pipeTo` only the end is seen, so only the
five seconds count. A stream of events (`text/event-stream`, asked for with
GET) that is read as a stream does not keep the page busy.

A page that reads the body of a `fetch`'s answer as a stream is given it in
one part if the gate had asked about the request (`answer.taken`) by then,
because how many parts a browser delivers one in is chance. One passed on
from outside can be a stream that goes on, so the page is given what has come
once nothing more has for 250 ms, or a second after the first of it. The two
seconds above count from what the browser delivers. Left as they come are the
text of an `XMLHttpRequest` that is not over, copies made with
`Response.clone`, a body handed to the browser itself, as in
`new Response(response.body)`, and streams of events asked for with GET.

A page is busy with `worker <url>` from when it posts a message to a `Worker`
or a `SharedWorker` until one has come back for it. The wait ends once the
worker has said nothing for two seconds. Those start once its script has
loaded, where the browser tells the page so: for a `Worker` made from an http or
https URL. One that has never said anything is
then not waited for again until it speaks. A page and a worker that go on for
five seconds after the last input are not waited for until they fall quiet.
Nor is a worker that was stopped, or whose script did not load.

A page is busy with `image <url>` while an image in the document loads. A lazy
image (`loading="lazy"`) counts only while some of it is in view, as the browser
may never load one that is not. A page that is hidden waits for no lazy image.

### Code on demand

Code a page loads on demand is work too, from when it is asked for until it
has run or failed, with the reason `import GET <url>`, so a screen is not
taken for settled while the code that draws it is on its way. An `import()`
is syntax that a page cannot watch, so the browser's network events say when
each request starts and ends, and the daemon passes them on with
`import.started` and `import.ended`: for each script, style sheet and preload
a document asks for, but not for what its own HTML named.

Then the code has to run:

- A script element says so itself, with `load` or `error`.
- For a call to `import()`, the probe imports the same URL again, which
  resolves or rejects once the module has run, as the page's module map
  answers it. It does so only once every such request has ended and only if
  none failed, and never for a URL that a script or link element has had, or
  that an import map would change. After a failure the browser would ask the server again, and
  could run code that the page never ran. So nothing is asked for or run
  that the page did not ask for or run itself.
- For everything else, such as imports that overlap in Firefox, and after a failure,
  the probe gives the page two more real frames.

Code that is there and awaits something that nothing pending will bring, such
as a timer of the virtual clock, does not hold the page for ever: once only that
is left, the wait ends after thirty real frames, about half a second. Two
would not do, as a large module can take longer to compile on a busy machine.

An answer can wait for the clock to move (a delay in the world, a service's
own timer), and settling does not wait for that answer. So neither
`hydration` nor an `import` keeps the page from settling while all that is
left are requests whose answers wait for the clock: the page may be held up
by them, and only `clock.advance` can end it. An `import` is such a request
itself, and its reason names it as a `fetch`'s does.

### Answers the page takes

The browser can say that an answer has arrived before the page has seen it.
What the page does with it can decide what becomes of the next one, so the
network gate gives a page one answer at a time, and waits until the page has
taken it ([world.md](world.md), "Holding responses"). The probe says so in its
reply to `answer.taken`:

- `true`: the page has taken the answer. It has read as much of the body as it
  began to read, and has then run the tasks that it had posted itself on a
  `MessageChannel` and, under a virtual clock, the timers due now. The probe
  looks for those up to twenty times after each step, once a task, so a page
  that goes on posting itself tasks is not waited for. A page that reads no
  body, or whose request failed, has taken the answer in the same way once it
  has been told of the response or the failure. A script element that runs as
  soon as it comes (a classic one whose `async` is true, as it is for one that
  a script creates) has taken its answer in the same way once it has run or
  failed.
- `false`: the page gave up on the request before it had a response.
- `null`: the page made no such request, or the daemon has already asked about
  each one it made. It is the reply for any other script too (a module, or one
  that is deferred, ordered or holds up the parser): that can wait for an
  answer that the gate holds behind its own. So it is for a script that the
  probe does not see: one inside another element that is added, or in a shadow
  root.

The daemon asks once about each such request that the browser tells it of,
whether or not the gate holds it, as soon as it hears of it. Several with the
same method and URL are told apart by that order. Of some the browser tells
nothing, so the probe forgets one that has been over for two seconds. Chrome can tell of one that
the page gave up on at once only after the next one like it, and those two are
then taken for each other.

A document with no such handler, one that has gone and a call that fails count
as `null`. For this command that is no tool error: the browser's word that the
answer has arrived is enough then. The same goes for tasks the probe cannot
see, such as a `setTimeout` under a real clock or an animation frame.

## Hydration

A page rendered on a server shows its controls before any script has run.
A tap that lands before the framework has attached its handlers does
nothing, or, worse, does what the bare HTML says, such as submitting a form.
So the probe holds the page busy with `hydration` until what the server sent
is live:

- The probe knows a page is one a framework will hydrate from marks the
  framework itself leaves in the document, and that it has hydrated from
  what the framework itself sets. Neither needs a change to the app.
- Each root in the document is waited for, and each part that streams in
  later counts from when it arrives. Where the framework hydrates a page in
  pieces, all the pieces it means to hydrate now are waited for.
- A part the app puts off until something happens is not waited for once only
  such parts are left. One put off until it is seen or touched is made live
  by the input that reaches it, and the input's own settling covers that. One
  put off until something an input does not bring about (a delay, a media
  query, a condition of the app's) can lose a tap, for a person too: the
  probe logs a warning that names it, and does not wait.
- A page that no framework will hydrate, such as one from Rails or Django,
  is not waited for. When a framework fails to start (its scripts have run
  or failed, and nothing is left that could hydrate the page), the probe
  stops waiting and logs a warning: the dead controls are the app's failure,
  for the test to find.
- When the probe can see that a framework will hydrate the page and cannot
  tell when it has (a version it does not know, say), it does not guess. It
  sends `hydration.unknown` with the framework's name and stops waiting for
  it. The daemon logs a warning and declares `hydration: <framework>` as
  nondeterminism.

## Leaving the page

When the page sets off for another one (a link, a form, `location.href`),
the top-level document's probe counts it as pending work, `navigation`,
from that moment until the new page's probe takes over, so the old page is
not taken for settled while the new one is on its way. A change within the
document (a fragment, `history.pushState`) and a navigation the page
handles itself (`NavigateEvent.intercept`) are not leaving. Going back or
forward in the history is leaving too, but Firefox does not tell the page
of a move to another origin, so there the probe sees it only once the page
goes.

A frame leaves its page as well. Its probe says `leaving` from the moment it
sets off and `navigation` once it goes, and the page around it is busy for as
long. The daemon sends `navigation.ended` to the frame and to the page that
the frame is in.

A page is not told of a navigation that brings no page: a download, an
answer with no content (204 or 205), or a failure. The browser tells the
daemon, which sends `navigation.ended` with the URL the page set off for.
The probe then stops waiting, unless it has since set off for another URL.
A navigation the page itself hears was aborted needs no command.

A link that downloads (`NavigateEvent.downloadRequest`) is pending work too,
`download`, and ends the same way. For every download the daemon sends
`navigation.ended` with `download` once the browser has the whole file, or has
given up on it, so the page settles with what it saved. Each one ends one wait,
because a page can ask for a file twice at once. Chrome does not say where a
redirect to a file began, so one for a URL that no wait is for ends the page's
first wait for a file.

Only the top-level document waits for the files of its own links. One that a link
in a frame starts, or a page opened in another tab, is recorded when it comes,
but no action waits for it.

## Opening a tab

A link, a form or `window.open` can open a tab. The browser tells the daemon of
it a moment later, while the page has nothing left to do. So the probe of the
document that opens it counts it as pending work, `tab`, from the click, the
submit or the call until the daemon sends that document `tab.opened`, and for a
second at most: a browser may refuse to open one, and the page does not hear of
that. A frame's holds the page around it, as its other work does. What the daemon
does then is in [platforms.md](platforms.md), "Tabs".

## The clock probe

Under a virtual clock (`clock.mode = "virtual"` in `[world]`, see
[`world.md`](world.md)), the clock probe takes over `Date`,
`performance.now`, `setTimeout`, `setInterval`, `requestAnimationFrame`,
the animations the page drives, `Math.random` and
`crypto.getRandomValues`, so that time moves only when the daemon moves it.

- **Starting.** The daemon writes a `ProbeClockConfig`,
  `{ now_ms, seed, soon_ms }`, into the clock probe's preload function
  text, such as
  `(send) => installClock(send, {"now_ms": 946684800000, "seed": 0, "soon_ms": 300})`.
  `now_ms` is the clock's current position as a `Date.now` value, so a
  document loaded after the clock moved starts where the clock is. The
  daemon replaces this preload script each time the clock moves.
  `performance.now()` is 0 at the document's start. Random numbers come
  from a fixed generator seeded with `seed` in each document.
- **Due now.** A timer due at or before the clock's position, such as
  `setTimeout(f, 0)`, runs as an ordinary task without waiting for the
  clock to move, and the probe reports busy with `timer` until it has
  finished. `requestIdleCallback` callbacks are timers due now. A timer due
  later waits for the clock to move, and does not keep the page busy.
- **Due soon.** Libraries put off work for a moment: form validation by a few
  milliseconds to gather it up, a search box until the typing stops, React by
  300 ms between showing one part of a page and the next. Nobody takes the
  page for done before that. So whatever waits for the page to settle, other
  than `clock.advance`, also runs the page's soon timers and moves the clock
  to them.
  - A timer is *soon* when it was set to fall due at most `clock.soon_ms`
    (300 by default) later. Those set by a soon timer's callback, by the
    promise reactions that follow it, or by the answer to a request that it
    sent, make a chain with it, as when React shows one part of a page after
    another. A request that the page cancels joins no chain, and the answer to
    one that no soon timer sent begins a chain of its own. A timer in a chain
    is soon only if it also falls due within a second of when the chain's
    first was set.
    A chain that has ended stays ended: nothing its timers set later is
    soon, so a page that polls for ever is not followed for ever.
  - An animation frame is soon in the same way, but a chain of frames ends
    `soon_ms` after its first. So most transitions finish, and an animation
    that asks for a frame in each frame is not sought out again after that.
    A frame that a timer asks for begins a new chain of frames, within the
    second of the timer's own chain.
  - An interval's first run is soon as a timer's is, since a library may wait
    once with `setInterval` and clear it then: RxJS does, and so does each
    Angular search box that waits until the typing stops. Its later runs are
    not soon, so a page that polls is not followed. One that is cleared after
    it has run, and set again with the same period in the same task, goes on
    as the same interval: React does so for each change that an effect with
    an interval depends on. What an interval's callbacks set is one chain,
    which began when the interval was set.
  - The probe gets `soon_ms` in its `ProbeClockConfig` and reports when the
    earliest pending soon timer falls due as `soon_due_ms`, on `idle` and
    on `busy`, and sends the message again when that changes. The marks
    (`busy` with only `input`, `clock` or `lifecycle`, and a fresh probe's
    `load`) never carry it and are never repeated. A frame posts its own
    with its reasons; the top-level document reports the earliest of all.
    So that a new frame's timers are not missed, a page is busy from when
    an iframe is added until its `load` event, or until the daemon says
    that no page is coming for it (`navigation.ended`, which the page that
    holds the frame gets too), and for two seconds at most. The frame's
    first report does not end that: Firefox shows a blank page in a new
    frame first, which has nothing to wait for. Once the frame has loaded,
    the page asks it for its reasons and waits for the answer, for at most
    500 ms. The frame looks for three drawn frames before it answers, so that
    what its observers and its framework begin just after `load` counts. A
    sandboxed frame that may run no scripts is not asked.
  - The daemon notes the clock's position when it starts to wait. Once the
    page is idle, or waits only for its hydration or for services that
    themselves wait on the clock, and `soon_due_ms` is at most a second after
    that position, it moves every clock of the session to it as
    `clock.advance` does, and waits on. Otherwise the page has settled. The limit does not move while
    it waits, so a page whose answers set new timers cannot keep it going.
    Typing waits twice, after the press that focuses the field and after
    the keys, so each has a limit of its own.
  - Moving the clock runs everything due by then, whoever set it, also in
    the services. Services' own timers and responses a world holds are not
    sought out: those wait for `clock.advance`, which itself moves exactly
    as far as it was asked to. A page on its way, below, is the exception.
  - A page on its way to another, or one that `app.open` opens, may wait for
    a service that itself waits for the clock, as one does that tries a
    failed call again a second later. Nothing can be asked of such a page:
    Chrome runs no script in a tab until the answer is there. So whatever
    waits for the page, `clock.advance` and going back or forward too, moves
    the clock to the services' next timers until they have answered. It does
    so only for a timer set since the request came, or an answer a fault
    holds, and by 60 seconds at most. The services have to stand still for
    three seconds of real time first, and for half a second before each move
    after that: one may be at work that no probe reports, with a timer beside
    it that gives up on that.
  - The page that comes then began at the time before, and is put where the
    clock is once it has settled (`clock.set`, below). A frame on its way to
    another page is not sought out.
  - The same goes for a page that the browser kept and shows again, on the
    way back or forward: its timers stood still while it was away.
  - A document that loads after such a move starts at the clock's new
    position, so the daemon replaces the clock's preload script before it
    moves on.
  - A wait that moved the clock writes one `advance` event with the reason
    `settle` when it ends, also when it ends in `not_idle`: from where to
    where, how many timers fired in all, and the action as its cause.
- **A page's own refresh.** A page with `<meta http-equiv="refresh">` loads
  itself or another again by the browser's own timer, as a page without
  scripts does that waits for work to be done. The probe puts it on the clock:
  it is a timer set as the page has loaded, and the navigation that the
  browser would begin on real time is cancelled. One due in 0 seconds is due
  now, so the page it leads to is the one that settles. A `Refresh` header
  stays on real time, since no script can read it, and so does an element in
  a browser without the Navigation API, or one added after the page loaded.
- **Moving.** `clock.advance` with `to_ms` runs every timer and animation
  frame due at or before `to_ms`, in due order (ties in the order they were
  scheduled), with the clock set to each one's due time while it runs, then
  leaves the clock at `to_ms`. Animation frames fall due every 1000/60 ms
  while a callback is waiting. A `to_ms` before the clock's position is a
  tool error. `clock.now` reads the clock and runs nothing. Every document
  of the page has its own probe; the daemon advances each one to the same
  `to_ms`: the frames first, in document order, then the top-level
  document last. So what a frame's advance leaves pending has been
  reported to the top-level document before its advance sends the
  `clock` mark, and the idle after the mark covers the frames too.
- **A page that began too early.** A document may load after the clock has
  moved on from where its preload script says it starts. `clock.set` with
  `to_ms` puts its clock there as if it had begun that much later: nothing
  runs, `performance.now` reads what it did, and each timer and animation
  frame has as long to go as before. Only the times it has read from `Date`
  stay that much early. A `to_ms` before the clock's position is a tool error.
- **Replies.** All three reply `ProbeClockState`: the clock's position, the
  number of timers and frames this command ran, the number still pending,
  and when the earliest is due (`null` when none is).
- **What escapes.** Time the probe cannot take over, such as a worker's
  timers or the compositor's own animations, keeps running on real time.
  The probe reports each kind once per document as
  `{"type": "clock.escaped", "api": ..., "detail": ...}`, and the daemon
  records it on the clock stream and declares it as nondeterminism.

## Service probes

A service probe runs inside a service (see [`services.md`](services.md)),
loaded at start-up with no change to the application:

- Node.js (20.6 or later): Spul appends `--import=<probe>` to any
  `NODE_OPTIONS` the service has, so wrappers such as `npm start` load it
  too.
- Python: Spul puts a directory first on `PYTHONPATH` whose
  `sitecustomize.py` loads the probe and then imports any `sitecustomize`
  the interpreter would otherwise have found.

- Ruby (3.3 or later): Spul puts the probe's directory first on `RUBYLIB`
  and adds `-rspul_probe` to any `RUBYOPT` the service has, so `bundle exec`
  and binstubs load it too.

Probes for different languages
follow this one contract, and one conformance suite checks each. The
messages are `ServiceProbeMessage` (probe to daemon) and
`ServiceProbeCommand` (daemon to probe).

### Connecting

The probe connects outward and never opens a port. Spul starts the
service with three variables (`ServiceProbeEnv`):

- `SPUL_PROBE_URL`: the daemon's WebSocket URL for service probes;
- `SPUL_PROBE_TOKEN`: a token the daemon signed for this session and this
  service. It admits one connection at a time for each process (`hello`'s
  `pid`): a later `hello` from the same process, such as one that ran
  `exec` (which keeps its pid) after a launcher loaded the probe, takes the
  place of its earlier connection, which the daemon closes;
- `SPUL_SERVICE`: the service's name in `[services]`.

Each message is one JSON text frame. The probe's first message is `hello`,
with `protocol` 1, the token, the service's name, its runtime's version,
its process id and the probe's own name and version. The daemon answers
`welcome` with the session, the world's clock (`virtual` or `real`), the
clock's position as a `Date.now` value, the seed and the service's
declared periodic work, or closes the connection with a reason when the
protocol is not one it speaks, or the token is wrong or for another
service.

A service can run several processes: workers forked by gunicorn or Node.js
`cluster`, or a child process that loads the probe again. Each process
connects on its own with its own `pid`, and a process forked after its
parent connected reconnects in the child (`os.register_at_fork` in
Python). The service is idle when every connected process is idle, and
its clock moves when every process's clock has. A service's workers
([`services.md`](services.md)) are processes of it like these. A probe that cannot
connect, or whose variables are missing, leaves the service running
unchanged and reports nothing: the daemon then treats the service as one
without a probe.

### What the probe reports

- `work`: the service's pending work (`ServiceWork`), sent whenever it
  changes, and once immediately after `welcome`. Each item is a request
  it is handling, a job queued or running, a timer due at or before the
  clock's position that has not finished, a message sent and not yet
  acknowledged, or work the application declared. The service is idle
  when `items` is empty, leaving out items marked `periodic`.
  `next_due_ms` is when the earliest timer not yet due falls due, leaving
  out periodic work, so advancing to the next timer ends.
- A job can be queued in one process and run in another, which the first
  cannot see. So a job that waits to run is an item with `queued` true, whose
  `id` is the queue and the job's `id` from its `record`s with a space
  between. The daemon stops counting such an item, whichever process reports
  it, once the service's processes together have recorded that job `started`
  as many times as `queued`, whatever order the messages arrive in. The
  process that runs the job reports it as an item without `queued` before it
  records `started`, and that one counts until it ends. A probe that only
  ever sees jobs run where they were queued can leave `queued` out.
  A job waits on after the process that queued it has gone, as long as the
  service has workers to run it. A probe records a job `queued` once the queue
  has taken it, so one that a queue drops as a duplicate, and says so, is not
  waited for. If a queue drops one in silence, settling waits for a job that
  never starts, and `not_idle` names it.
- A worker can start a job before the process that queued it has recorded it
  `queued`. So that the timeline has the two in one order in each run, a probe
  reports the job's item before it asks the queue to take the job, and the
  daemon then holds the record that it `started` until the other is there, for
  a second at most. Some queues give a job its `id` only as they take it. For
  those, a probe reports a `message` with `queued` true whose `id` is the
  queue, and leaves it out once it has recorded what it queued. While another
  process of the service reports one, the daemon holds the start of a job on
  that queue that it has heard nothing of yet. After a start has waited its
  second, no other waits for that process until it has left the message out.
- Where the queue has room for it, the probe sends the trace along with the
  job, so the job runs in the trace it was queued in. A job queued for
  later, such as one that is tried again in ten minutes, is not work until it
  is due. Its `queued` record has `due_ms`, when that is on the clock, as a
  `Date.now` value, and the daemon counts the record only once the clock has
  reached it. So a job that failed and waits for its next try is not work,
  though the process that queued it first may report its item still. From
  then on the job waits to run like any other, and while the service has
  workers it needs no item to do so. Until then the daemon takes `due_ms` for a timer of the service's: `clock.advance` to the
  next timer goes there, and a longer advance stops there. The probe leaves
  it out of `next_due_ms`, as only the daemon knows when another process has
  taken the job.
- A job taken off its queue before it started, as when a shop calls off a
  reminder, is recorded as `cancelled`. It ends the oldest `queued` record of
  that job that has neither started nor been cancelled, as `started` does,
  whether that one was due yet or not, and no run follows it. A probe records
  it only once the queue says that it removed the job, and for each job by
  id: one cancelled while it runs ends as `finished` or `failed`.
- A queue library that looks for work over and over does so on real time, a
  different number of times in each run. The statements it runs to look for
  jobs, to claim them and to say it is alive are not recorded as queries:
  the `job` records tell that story.
- Each probe offers the application one call to declare work, in its own
  language's style (such as `declare(id)`, which returns a function that
  ends it). Work declared with the name of one of `welcome`'s `periodic`
  entries is periodic: the probe marks it `periodic` and reports its `id`
  as that name. Work the probe sees for itself (requests, jobs, timers) is
  never periodic.
  The daemon settles an action when the client and every service in the
  slice are idle, and cross-checks each probe's claim against its own count
  of the service's traffic still open in the world.
- `record`: something the service did, for the service stream: a request
  received or answered, a query, a job's step (`ServiceBody`), with its
  origin, whose process is `service:<name>` for the service in `hello`
  (the daemon drops any other). The probe takes the trace from the
  `traceparent` header of the request it serves, and adds that header to
  every HTTP call the service makes while serving it.
  A query's `statement` is the text the driver sends, with its parameters
  as the driver's placeholders and each run of whitespace as one space;
  literals written into the text stay as they are. A command to Redis is a
  query as well (see "Redis" below), and so is one to MongoDB (see "MongoDB"). SQLite runs
  inside the service, which changes what is work (see "SQLite").
- `escaped`: a time source, thread or native extension the probe could not
  take over, once per kind. The daemon records it on the clock stream and
  declares it as nondeterminism.
- `blocked`: a connection to another machine that did not go through Spul's
  proxy, which the probe refused, each time ([`services.md`](services.md),
  "Requests to the outside"). `host` is the name the service asked for, or
  the address when the probe saw no name. The daemon records it as a refused
  request.
- `log`: as in the page.

### Redis

A probe that knows the service's Redis client does this for each command:

- **What it records.** A `query` once the command is answered. `statement` is
  the command and its keys, never a value or another argument, as a value may
  be a secret and often holds a time or a random id. For a script it is the
  command, the name the library gives the script if it gives one, and the
  keys. `rows` is how many values the answer holds: the length of a list, 0
  for nothing, else 1. Each command of a pipeline or a transaction is
  recorded by itself. One that Redis answers with an error is not recorded,
  as a query that fails is not.
- **Which database.** The probe gives the server's `host:port` as `database`,
  and the daemon puts the name from `[databases]` in its place.
- **What is work.** A command is work until it is answered, as a query is. A
  read that blocks until there is something to read (`BLPOP`, `BZPOPMIN`,
  `XREAD` with `BLOCK`) is not, nor is a subscription.
- **Time.** The timeout of a blocking read is a timer of the session's clock:
  the probe has Redis wait without one, and ends the read (`CLIENT UNBLOCK`)
  when the clock reaches it. A queue library's worker that waits for its
  next delayed job has to wake when `clock.advance` makes it due; where the
  library has a better way to wake it, the probe uses that.
- **Queue libraries.** What a library such as BullMQ asks Redis for itself is
  neither recorded nor work. Its jobs are, as `job` records: a delayed one
  has `due_ms`, and from when the clock reaches it until it has run, the
  session is busy with it. To follow a job from one process to another, the
  probe may keep marks of its own in the app's Redis, in the job's options or
  under keys that expire.

### MongoDB

A probe that knows the service's MongoDB driver does this for each command:

- **What it records.** A `query` once the command is answered. `statement` is
  the command, the collection, and in braces the fields that its filter
  names, each once and in the order the filter has them:
  `find orders {customer, lines.sku}`. A field inside `$and`, `$or` or `$nor`
  counts as one of the filter's own, and inside an `$elemMatch` it has the
  path to it. An operator, a value and an update's new contents are left out,
  as a value may be a secret and often holds a time or a random id. An
  aggregation has its stages in place of the fields, each with those of a
  `$match`: `aggregate orders [$match {status}, $group, $sort]`. A command
  with no filter has none, as `insert orders`; one on no collection is its
  name alone, as `commitTransaction`. A command with several filters, as an
  `update` of several, has the fields of them all, each once. A `bulkWrite`,
  which can be on several collections, names each once and no fields:
  `bulkWrite orders, lines`.
- **How many rows.** For a read, how many documents came in the answer, or how
  many values for a `distinct`; a `count` has 1. For a write, the `n` of the
  answer: how many it inserted, matched or deleted, those an upsert added
  included. For a `findAndModify`, 1 or 0. A write that asks for no
  acknowledgement has 0, and is over once it is sent. A cursor's next batch is
  a `getMore` of its own.
- **What it does not record.** A command that MongoDB answers with an error, a
  write with errors whose `n` is 0, and an empty answer to a `getMore` that
  waited for something new, as how many of those there are depends on real
  time.
- **Which database.** The probe gives the server's `host:port` as `database`,
  and the daemon puts the name from `[databases]` in its place.
- **What is work.** A command is work until it is answered, and so is waiting
  for a connection to send it on, and the driver's wait before it tries
  something again. A `getMore` that waits for something new,
  of a change stream or a tailable cursor, is not.
- **What the driver asks for itself** (`hello`, signing in, `ping`,
  `endSessions`, `killCursors`) is neither recorded nor work.
- **Time.** The driver's own timers, by which it watches the server and its
  connections, keep to real time and are no timers of the session's clock.
  Its ids (`ObjectId`) and the app's dates come from the session's clock, and
  what is random in an id from the session's seed: where the driver draws that
  from a source the probe does not take over, as PyMongo does, the probe seeds
  the driver's own generator.
  The ids by which MongoDB knows the driver's sessions (`lsid`) are never
  seeded: it refuses a write from a session that seems to go back.

### MySQL and MariaDB

A query to one is recorded, and is work, as one to Postgres is, but for this:

- **What it records.** `statement` is the text that the app gave its driver,
  before any values are put into it: many drivers write those into the text
  themselves, where they may be a secret, a time or a random id. So its
  placeholders are the driver's own, `?` or `%s`. Each run of whitespace
  outside quotes is one space. Quotes are `'`, `"` and backticks, and in the
  first two a backslash keeps the character after it from ending them.
  `database` is the name of the connection's database on the server, or `(none)`
  if it has none.
- **How many rows.** How many rows came, or for a statement that returns none
  the number of affected rows in the server's answer. By that count an update
  that changes nothing may have 0, or, if the driver asks for the rows it
  found, 1, and an insert that turns into an update has 2.
- **Time.** Under a virtual clock, a probe has each connection of the service
  read the session's time: before a statement, it sends
  `SET timestamp = <seconds since 1970, with a fraction>` on the same
  connection if the clock has moved since it last did, or the connection is
  new or was reset. So nothing comes between two statements while the clock
  stands still, and `ROW_COUNT()` and `FOUND_ROWS()` answer for the statement
  before them. These statements of the probe's own are neither recorded nor
  work of their own.
- **Times it cannot have.** A server takes 0 or less to mean the real time, and
  some know no time after 2147483647, which is in January 2038. A probe sends
  1 for an earlier time and 2147483647 for a later one, whatever the server,
  and `escaped` once.

What a driver asks for itself, such as signing in, choosing a character set or
`COM_PING`, is neither recorded nor work, but opening a connection is work
until it is open.

### SQLite

SQLite is a library in the service's own process. A probe that knows the
library through which the service uses it does this for each connection:

- **What it records.** A `query` for each statement that ran, as for any
  other database. A statement that answers rows gives them one at a time, so
  it is recorded once it has given the last, or once the service is done with
  it: it closes, resets or drops it, or runs another statement after it took
  single rows of this one. `rows` is how many it gave by then, or how many it
  changed. A text of several statements that is run in one call is one record,
  with `rows` 0. A statement that failed is not recorded, and neither is a
  `PRAGMA`, as how many there are depends on how many connections a pool
  opened.
- **Which database.** The probe gives the file's absolute path, with its links
  followed, as `database`; of a file that is not made yet, with those of its
  directory followed. The daemon puts the name from `[databases]` in its place,
  and for another file inside the service's working directory its path from
  there, with `/` between its parts. A database in memory is `:memory:`.
- **What is work.** A statement that the service's own thread runs is none: the
  service does nothing else meanwhile, and what it was asked for is work
  already. One that a library runs on another thread is work until it is
  answered, and so is opening such a connection.
- **Time.** In a session with a virtual clock the probe puts functions of its
  own in the place of SQLite's functions for the time, and of the ones behind
  `CURRENT_TIMESTAMP`, `CURRENT_DATE` and `CURRENT_TIME`, before the service's
  first statement on the connection. They give what SQLite's own give for the
  session's time wherever those read the clock: for `'now'`, for no time at
  all, and for `'subsec'` or `'subsecond'` in the time's place. The probe keeps `trusted_schema` on, as SQLite otherwise
  refuses such a function in a default or a trigger. A function of the same
  name that the service defines itself comes first. A library that takes no
  functions keeps the real time, which the probe reports as `escaped`. The
  time SQLite waits for a lock is real.

### What the daemon asks

- `clock.advance` with `to_ms` runs every timer due at or before `to_ms`
  in due order, then leaves the clock there, as in the page; `clock.now`
  reads the clock. Both are answered by a `reply` with the same `id` and a
  `ProbeClockState`. The daemon moves every service's clock and the
  page's to the same position, the services first, and settles after.
- Under a virtual clock the probe takes over the runtime's clock and
  timers and seeds its random numbers with `seed`, as the page's clock
  probe does. In Node.js that is `Date`, `performance.now`,
  `process.hrtime` and `hrtime.bigint`, `setTimeout`, `setInterval`,
  `setImmediate`, `Math.random`, `crypto.getRandomValues`, `randomUUID`,
  `randomBytes`, `randomFill`, `randomFillSync` and `randomInt`; in Python `time.time`, `time.monotonic`,
  `time.perf_counter` and their `_ns` forms, `datetime.datetime.now`,
  `utcnow` and `date.today`, `time.sleep`, `threading.Timer`, the
  asyncio loop's clock and timers, the `random` module and `uuid.uuid4`; in Ruby `Time.now`, `Time.new` without arguments, `Date.today`,
  `DateTime.now`, `Process.clock_gettime` for the real and monotonic
  clocks, `sleep`, `Random`, `Kernel#rand`, `SecureRandom` and `OpenSSL::Random`. A wait with a
  deadline inside the language's own library (in Ruby `Queue#pop`,
  `ConditionVariable#wait`, `Thread#join`, `IO.select` and
  `Timeout.timeout`; in Python `queue`, `threading.Event`, `subprocess`,
  `selectors` and `concurrent.futures`) keeps to real time, so that a server's idle threads and its database's
  timeouts still work.
  Anything else that reads time or schedules on it is reported as
  `escaped`. Under a real clock it takes nothing over and only reports.
  Each service and each of its workers get seeds of their own, made from the
  world's seed, the service's name and the worker's place in `workers`, so
  that two of them do not make the same random ids. Processes that a
  service starts by itself are sent the same seed. Python's and Ruby's probes
  mix in which fork a process is. Node.js's does not, so the Node.js
  processes a service starts, such as the forks of a cluster, draw the same
  numbers as it.
- A `reply` with `error` instead of `result` is a tool error, never a pass
  or a fail.

## Changing it

The channel name and the global's name are fixed, as are the service
probe's variables. Adding a command means adding a `ProbeCommand` or
`ServiceProbeCommand` variant and its reply shape here and in the schema,
in a contract pull request. Command types are names like `hitTest` or, for a
family of commands, dotted names like `clock.advance`.
