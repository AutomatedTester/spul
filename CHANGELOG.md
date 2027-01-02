# Changelog

What changes for people who use Spul, newest first. [Versions, and what may
change](https://github.com/spul-dev/spul/blob/trunk/docs/versions.md) says what
each kind of release may do. Changes that break something come first in a
release, under "Breaking changes".

## Unreleased

The first release. Spul builds and tests web apps and the services behind them.
It is young: [What Spul does not
do](https://github.com/spul-dev/spul/blob/trunk/docs/limits.md) is worth reading
before you start.

### Getting started

- `npm install --save-dev @spul/test`, then `npx spul init`, which finds your app,
  works out how to run it and writes a first test. [Your first
  test](https://github.com/spul-dev/spul/blob/trunk/docs/first-test.md) goes on
  from there.
- It runs on Linux with glibc 2.28 or newer, macOS and Windows, with Node.js 22.18
  or newer, in Chrome, Edge and Firefox. CI tests Chrome and Firefox on Linux and
  Windows, and much less on macOS and in Edge. It gets a browser when the machine
  has none.

### Tests

- Tests find things by role and name, and act with real input. They have no waits
  and no retries: Spul goes on once the app has settled.
- When a test fails that passed before, Spul names the first thing that differs
  between the two runs, down to a database query where Spul records
  them.
- In a test with a `[world]`, which `spul init` writes, Spul controls the clock and
  the seed. Requests go only to what `spul.toml` names: services, fixtures, recorded
  tapes, and hosts that you let through.
- Test files run side by side, also where the app has a server: each test gets
  services of its own, on free ports.
- One component can be tested alone, in a real browser.
- `spul test --affected` runs only the tests that a change can reach, and `spul
  gaps` lists what a change leaves untested.
- `spul view` shows each step of a run: the page, the network, and what the
  services did.

### Apps and services

- Next.js, Nuxt, React, Vue, Angular, Rails, Django, FastAPI, Express, NestJS and
  Flask are tested in CI. [Supported
  frameworks](https://github.com/spul-dev/spul/blob/trunk/docs/frameworks.md) has
  the versions, browsers and systems.
- Spul follows services in Node.js, Python and Ruby from the inside, and gives each
  test its own Postgres, MySQL, MariaDB or Redis data.

### Coming from another tool

- `spul record` records a WebdriverIO or Selenium suite, and a Cypress suite in
  Firefox, without changing its tests.
- There are guides for moving tests from
  [WebdriverIO](https://github.com/spul-dev/spul/blob/trunk/docs/coming-from-webdriverio.md)
  and
  [Playwright](https://github.com/spul-dev/spul/blob/trunk/docs/coming-from-playwright.md).

### Coding agents

- `spul init` writes rules, skills and subagents for coding agents, and `spul mcp`
  offers every method of Spul as a tool. Capabilities limit what an agent's
  sessions may do.
