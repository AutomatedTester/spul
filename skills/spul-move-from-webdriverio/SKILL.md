---
name: spul-move-from-webdriverio
description: Move a project's WebdriverIO tests to Spul, one spec file at a time, and show that each new test catches what the old one did. Use when a person asks to convert, port or replace WebdriverIO tests.
---
# Move from WebdriverIO

Move one spec file, show that it works, then take the next. Both suites stay in the
repository until a person says that the old one can go. Do not translate line by
line: read what each test is about, and write that.

## Steps

1. **Sort the specs.** Read `wdio.conf.*` with what it imports, then the specs,
   page objects and custom commands. Some tests stay in WebdriverIO, as Spul has
   nothing for them. They need:

   - Safari, Edge or Appium, or a site the project does not build;
   - a file upload, a drag, or a key pressed by itself (Enter after typing works);
   - what is inside an iframe, or a link that opens a new tab;
   - a yes to the browser's own `alert`, `confirm` or `prompt`;
   - screenshots that are compared;
   - Cucumber: there is nothing that runs `.feature` files.

   Tell the person which these are, with the reason. Of the rest, start with the
   spec that needs the least set up, unless they named one.

2. **See the old spec pass.** Start the app as the project does, and run that spec
   alone, such as with `npx wdio run wdio.conf.js --spec <file>`. A test that fails
   now, or passes only when it is retried, is not one to copy: tell the person. If
   it cannot run here, say so and go on.

3. **Let Spul start the app.** If `spul.toml` runs it already, skip this. Otherwise
   `{{command init --config}}` writes the tables for the web frameworks it knows. In
   a project without a `spul.toml` it also writes a first test and the
   `{{literal test}}` script, unless one is there.
   For another app, write a `[services.<name>]` with `start`, `runtime` and
   `port`, a `[slices.<name>]` that lists it, and `slice` in `[world]`. That is
   what `baseUrl` and `onPrepare` did. Tests open the app at `http://<name>/`.
   Spul runs the `{{literal test}}` script of `package.json`. If that is WebdriverIO, name it
   `test:wdio` and give `{{literal test}}` to the new tests:
   `node --test --test-concurrency=1 "e2e/**/*.test.ts"`. If it runs unit tests, keep
   them: put `&&` and that command after them.

4. **Read the page.** Do what the test does, one action at a time, and read the
   roles and names that are there:

   ```sh
   {{call build.run}}
   {{call session.new}}
   {{call app.open {"session": "<session>", "url": "http://shop/"}}}
   {{call tree.get {"session": "<session>"}}}
   {{call act.perform {"session": "<session>", "intent": "tap", "locator": {"role": "button", "name": "Sign in"}}}}
   ```

   A CSS selector says nothing of the name, so do not guess it from the code. If
   the project replays tapes, or has answers for one test alone, start the session
   with `{{param session.new test}}` set to that test's name. Call
   `{{tool session.end}}` when you know the steps.

5. **Name what has no name.** A control that the page gives no name, or several
   with the same one, such as "Remove" on each line of a basket, cannot be told
   apart. That is so for a person with a screen reader too. Change the app: an
   `aria-label` on the control, or on the `li` or `section` around it to look
   inside. Change no more than the test needs, and list each change for the person.

6. **Write the test.** Give it the old one's title, so that both can be
   compared:

   ```ts
   import { expect, test } from "@spul/test";

   test("adds to the basket", async (session) => {
     await signIn(session);
     await session.app.role("listitem", "Oak board").button("Add to basket").tap();
     await expect(session.app.role("text", "Total: £30")).toBeVisible();
   });
   ```

   If the project already has a helper for Spul tests, use that. The table below
   has the commands. Each test starts in a new browser: what a `before`
   or an earlier `it` did, the test does itself, through a function they share.
   `toBeHidden()` passes for a name that was never there, so first check the same
   element with `toBeVisible()`, while it is.

7. **Run it.** `{{call test.run {"selection": "affected"}}}`. Each test you wrote
   must be in `{{field test.run items}}` with the outcome
   `{{value test.run items.outcome pass}}`. One that is missing is in a file that the
   `{{literal test}}` script does not run.

8. **See it fail.** For each test, break in the app what it is about, and run it as
   in step 7. It must be `{{value test.run items.outcome fail}}`, for that
   reason. If it passes, it checks less than the old one did: go back to step 6.
   Put the app back and run it once more.

9. **Hand it over.** Say for each old test: moved, or stays and why. Name every
   check you left out or made weaker, and every change to the app. Delete the old
   spec only if the person asked for that.

## Commands

| WebdriverIO | Spul |
| --- | --- |
| `browser.url("/a")` | `session.open("http://<name>/a")` |
| `$("button=Pay")`, `$("aria/Pay")`, a CSS selector | `session.app.button("Pay")`, or `session.app.role(role, name)`. The whole name; for a part of it, `{ contains: "Pay" }` in its place |
| `$(a).$(b)`, `$$(a)[1]` | Inside something with a name: `session.app.dialog("Payment").button("Pay")` |
| `click`, `moveTo`, `scrollIntoView` | `tap()`, `hover()`, `scroll()` |
| `setValue(v)`, `clearValue()` | `type(v)`, which replaces what is there; `type("")` |
| `addValue(v)` | `type(old + v)` |
| `keys("Enter")` after typing | `type("mug\n")` |
| `selectByVisibleText(v)` | `choose(v)` |
| `click` on a checkbox to set it | `check()`, `uncheck()`: they press only if they have to. A box that the page hides is pressed on its label. If that has none a person can see, or the box has `display: none` or `visibility: hidden`, leave that test where it is, and say so |
| `browser.back()` | `session.lifecycle({ event: "back" })` |
| `browser.refresh()` | `session.reload()` |
| `waitForDisplayed`, `waitUntil`, `pause` | Nothing if it only waited. If it checks something, `toBeVisible()`, or `toBeHidden()` with `reverse: true` |
| `pause(ms)` for a timer of the app, longer than 300 ms | `session.caller.call("{{literal clock.advance}}", { session: session.id, ms })` |
| `toBeDisplayed`, `not.toExist` | `toBeVisible()`, `toBeHidden()` |
| `toHaveText(t)`, `getText()` | On a heading, button, link or cell: `toBeVisible()` on that role and name. Otherwise on `role("text", t)`, one for each part if there is markup inside |
| `toHaveValue`, `toBeEnabled`, `toBeDisabled` | The same |
| `toHaveTitle(t)` | `toBeVisible()` on `role("document", t)` |
| `toBeChecked`, `toBeSelected` on a checkbox or radio | `toBeChecked()`, `toBeChecked(false)` |
| `toBeSelected` on an option | `toBeSelected()`, `toBeSelected(false)` |
| `toHaveUrl(u)` | `expect(session).toHaveURL(u)`. `*` matches any run of characters, and a `u` that starts with `/` leaves out the origin. Write it as the browser does: `/caf%C3%A9` |
| `toHaveAttribute("aria-current", v)` | `toBeCurrent()` |
| `toHaveAttribute` of another | The same, where `*` in the value matches any characters. `(name, false)` when it is not there |
| `toBeElementsArrayOfSize(n)` | `toHaveCount(n)`, of the matches a person can see, so not the options of a closed `<select>`. Prefer what must be there, by name, where the test is about that |
| `browser.mock` of another host | `[world.fixtures.<name>]`, with `match` and `response`. For the page's own request, with `headers = { "access-control-allow-origin" = "*" }` |
| `browser.mock` of a service Spul runs | A fault of the kind `answer` in `[[world.overrides]]`, for that test. Its `tests` is `<package>::<title>`, or `<package>::<describe> > <title>` |
| `browser.execute`, `getCSSProperty` | What a person would see of it. If there is nothing, say so |
| `retries`, `specFileRetries` | Nothing |

The clock starts on 1 January 2000. A test that compares with today's date needs
`clock.start` in `[world]`, or its own dates.

## Never

- Copy a wait, a retry or a CSS selector, or add a test id to find something by.
- Drop a check to get a test to pass. Name what you could not move.
- Change what the app does. A name for a control is all that a move may add.
- Let a test reach a real host, or record a tape, unless a person asked.
- Count a tool error as a pass or a fail: {{skill spul-run-tests}} says what to do.
