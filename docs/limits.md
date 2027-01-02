# What Spul does not do

Spul is for web apps that you build yourself, and the services behind them. This
page says where it stops, so that you can tell before you try it. What CI tests,
and where, is in [Supported frameworks](frameworks.md).

## Your app

- **Mobile apps: not available yet.** Spul does not test apps for iOS or
  Android. A web app can be tested in a desktop browser at a phone's size, with
  its user agent and, in Chrome and Edge, its touch screen.
- **Sites you do not build.** Spul can open and record any page. It gets its
  best results from what only an app's own team can give it: the build, to know
  which tests a change reaches, and the services, to run them on the test's own
  time and data.
- **Browsers other than Chrome, Edge and Firefox.** There is no Safari. Edge is
  built from the same source as Chrome, so in Edge CI only checks, each night
  on Windows, that it starts and opens a page.
- **macOS.** CI tests Spul on Linux and Windows. On a Mac it tests how Spul
  acts on a page, in Chrome, each night.
- **Celery and Sidekiq on Windows.** Celery does not support Windows, and
  Sidekiq has not been tried there.

## Your services

- **Languages.** Spul follows services in Node.js, Python and Ruby from the
  inside. One in another language runs too, but Spul sees only its traffic. It
  cannot tell when that service's background work is done, its clock is the real
  one, and each run says so.
- **Databases.** Spul starts the Postgres (13 or later), MySQL (8.0 or later),
  MariaDB (10.11 or later) and Redis that are installed on your machine, and
  gives each test its own data. It does neither for SQLite, MongoDB or any
  other. Queries to MySQL and MariaDB are recorded, and read the session's
  clock, from Node.js alone so far.
- **Queues.** It follows jobs on pg-boss, BullMQ, Celery, Procrastinate,
  Django's own tasks, Active Job and Sidekiq without a change to your app. For
  another queue, your app says when a job is queued and when it runs.
- **Libraries.** Each probe follows the servers, drivers and clients that its
  page names: [Node.js](../probe/node/README.md),
  [Python](../probe/python/README.md) and [Ruby](../probe/ruby/README.md).
  Queries through any other driver, such as postgres.js, are not recorded.

## Your tests

- **Tests written with Spul's client are in TypeScript or JavaScript.** Your unit
  tests stay in the language and the runner they have.
- **A suite in some other tools is recorded, and no more.** `spul record` runs
  your suite once and keeps what happened for you to read. Nothing is played
  again. Spul does not wait for the app in those tests, or find what first
  differed between two runs. When the suite fails, all that was recorded is
  marked as failed. To have more, write the test with Spul's client.
  - [WebdriverIO](adopting.md#record-the-suite-you-have) and
    [Selenium](coming-from-selenium.md): once the suite's settings point at Spul.
    Selenium is tried in Python, JavaScript and Java.
    With `--grid`, the browsers are on
    [your Selenium Grid](coming-from-selenium.md#on-a-selenium-grid). Its address
    has to be `http`, so a hosted Grid does not work yet.
  - [Cypress](coming-from-cypress.md): as it is, in Firefox only. Its runs in
    Chrome, Edge and Electron are not recorded.
  - Playwright and Puppeteer: not at all.
- **Spul's client finds elements by role and name.** There are no CSS
  selectors, XPath or test ids. A control that has no accessible name needs one,
  unless it is the only one of its role.
- **Its actions are tap, type, choose, check, uncheck, press, upload, scroll and
  hover.** There is none yet to drag something, or to click twice, with the right
  button or with a key held.
- **A link with a `download` attribute** asks for its file without Chrome telling
  anyone. In a test with a `[world]`, a fixture or a tape cannot answer that, and
  the action is a tool error; a service of the slice can. A file that the page
  makes, or that the server sends as an attachment, works in both browsers.
- **Several files at once.** An action that opens several new tabs, each for a
  file, waits for the last one's alone; the others are recorded. One that saves
  several files of one name is a tool error in Chrome, which writes each over the
  last.
- **A date is typed as its value**, such as `type("2026-12-31")` or
  `type("14:30")`, however the browser shows it. Spul presses the keys that a
  person would, in the order that the browser's language has. In some languages,
  such as Arabic and Persian, it does not know that order, and says that it could
  not tell. No key sets a colour input, so nothing can yet. Nor can a date be typed
  whole into a page that leaves as soon as the field changes: that fails.
- **A slider is typed as its value** too: `role("slider", "Volume").type("70")`. Spul
  presses the slider, then the keys that take it there, and the page hears of each
  value on the way. A value more than a thousand key presses away is a tool error, and
  so is one that no key leads to when `step` is `any`. One that the page draws itself has no value to type: press its
  keys.
- **Closed shadow roots.** Spul sees into frames, those of another site too,
  and into open shadow roots, but not into a closed one.
- **Frames that a script writes into** with `document.write`, as some older text
  editors do, and frames that are turned or skewed. Spul shows what is in them,
  but an action there may not work.
- **Scaled frames of a sibling subdomain**, such as one of `pay.shop.com` in a
  page of `www.shop.com`, when a transform or `zoom` changes its size or that of
  a frame around it. A tap, a hover or a scroll there is a tool error.
- **Tabs.** A test goes with the app into a tab or a window it opens, and back when
  that closes: `session.lifecycle({ event: "close_tab" })` closes it. It cannot
  switch between tabs that stay open, or see a link lead into one that is open
  already.
- **New tabs without an opener, in Chrome**, which is what `target="_blank"` opens
  unless the link has `rel="opener"`. Chrome often runs the page's scripts before
  Spul's there: [a bug of Chrome's](https://issues.chromium.org/issues/601933383).
  From Chrome 160, Spul gets around it where a `[world]` answers the page's
  requests: the tab's page loads as if by the reload button, and the site is asked
  for it once. In Chrome 159, without a `[world]` or with `network = "open"`, and
  after a form that posts, the action often ends in a tool error. Firefox has no
  such bug.
- **PDFs in Firefox.** A link to one ends in a tool error, as Spul cannot tell that
  Firefox's own viewer has loaded.
- **Going back and forward, and being offline, work. Other events around the app
  do not yet**, such as going to the background or getting a push message.
- **A service worker or shared worker may still reach the network** of an app that
  is offline. Chrome stops theirs only in a test with a `[world]`, and Firefox
  not at all. In Firefox, a request that another worker makes in such a test never
  ends while the app is offline, if the app is at an `http:` address.

## Runs that repeat

A run repeats exactly when Spul controls all that can change it. It says so in
the result when something got past it:

- **Real time.** Timers in a web worker, animations that the browser runs by
  itself, and time that native code reads keep to the real clock. So do
  `CURRENT_TIMESTAMP` and SQL's other keywords for the time in a query, though
  `now()` does not, and the time after which Redis drops a key.
- **Real hosts.** A host that you let through to the network can answer
  differently each time.
- **Services speak HTTP to the outside.** In a test that reaches only what
  `spul.toml` names, a service's WebSockets, gRPC and SMTP to other machines are
  refused. One that a native library opens by itself, or a service in a language
  that Spul does not follow, may get past Spul unseen.
- **Old recordings.** A tape holds what a real service said on the day it was
  recorded. `spul tapes check` sends its `GET` and `HEAD` requests again, and
  says which answers have changed their shape.

[The world contract](../spec/world.md) and [the services
contract](../spec/services.md) have the exact rules.

## When Spul cannot tell

It says that, and never passes or fails the test for it. A tool error is Spul's
problem or the setup's, not your app's.
