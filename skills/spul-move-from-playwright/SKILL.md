---
name: spul-move-from-playwright
description: Move a project's Playwright tests to Spul, one spec file at a time, and show that each new test catches what the old one did. Use when a person asks to convert, port or replace Playwright tests.
---
# Move from Playwright

Move one spec file, show that it works, then take the next. Both suites stay in the
repository until a person says that the old one can go. Do not translate line by
line: read what each test is about, and write that.

## Steps

1. **Sort the specs.** Read `playwright.config.*`, then the specs, fixtures and page
   objects. Some tests stay in Playwright, as Spul has nothing for them. They need:

   - WebKit, a phone's touch or user agent, or a site the project does not build;
   - a download, a double or right click, a drag by a number of pixels, or a file dropped on
     the page from outside;
   - a date field or a slider: `type` leaves a date empty, and passes;
   - a location, a permission, dark mode, cookies, headers or being offline;
   - an iframe, a new tab, two pages at once, or a yes to the browser's own `confirm`;
   - screenshots that are compared, or Python, Java or C#: Spul's client is in TypeScript.

   Tell the person which these are, with the reason. Of the rest, start with the
   spec that needs the least set up, unless they named one.

2. **See the old spec pass.** Run it alone, in the browser that Spul uses:
   `npx playwright test <file> --project <name>`, where that project has
   `channel: "chrome"`, or `"msedge"` for Edge. If none has, add one in a copy of the
   config beside it, name it with `--config`, and delete it after. Without a channel,
   Playwright runs browsers of its own: Chrome Headless Shell, and a Firefox and a WebKit
   with its patches. A test that passes there and fails in Chrome has met a difference
   between browsers: tell the person. So too for one that fails now, or passes only when
   it is retried: it is not one to copy. If it cannot run here, say so and go on.

3. **Let Spul start the app.** If `spul.toml` runs it already, skip this. Otherwise
   `{{command init --config}}` writes the tables for the web frameworks it knows. In
   a project without a `spul.toml` it also writes a first test and the
   `{{literal test}}` script, unless one is there.
   For another app, write a `[services.<name>]` with `start`, `runtime` and
   `port`, a `[slices.<name>]` that lists it, and `slice` in `[world]`. That is
   what `webServer` and `baseURL` did. Tests open the app at `http://<name>/`.
   Spul runs the `{{literal test}}` script of `package.json`. If that is Playwright, name it
   `test:playwright` and give `{{literal test}}` to the new tests:
   `node --test --test-concurrency=1 "e2e/**/*.test.ts"`, in a directory that is not
   Playwright's `testDir`. If it runs unit tests, keep them: put `&&` and that command
   after them, and have them leave out that directory (Vitest: `--exclude 'e2e/**'`).

4. **Read the page.** Do what the test does, one action at a time, and read the
   roles and names that are there:

   ```sh
   {{call build.run}}
   {{call session.new}}
   {{call app.open {"session": "<session>", "url": "http://shop/"}}}
   {{call tree.get {"session": "<session>"}}}
   {{call act.perform {"session": "<session>", "intent": "tap", "locator": {"role": "button", "name": "Sign in"}}}}
   ```

   A CSS selector or a test id says nothing of the name, and `getByRole` and `getByText` take a
   part of it in any case, so do not guess it from the code. If the project replays tapes, or
   has answers for one test alone, start the session with `{{param session.new test}}` set to
   that test's name. Call `{{tool session.end}}` when you know the steps.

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

   If the project already has a helper for Spul tests, use that. The table below has the commands.
   `{{literal expect}}` takes an element, and has no `.not`: for any other value use
   `node:assert`. Each test starts afresh: what a `beforeEach`, a fixture or `storageState`
   did, the test does itself, through a function they share. `toBeHidden()` passes for a name
   that was never there, so first check the same element with `toBeVisible()`, while it is.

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

| Playwright | Spul |
| --- | --- |
| `page.goto("/a")` | `session.open("http://<name>/a")` |
| `getByRole(role, { name })`, `getByLabel`, `getByPlaceholder`, `getByAltText`, `getByTitle`, `getByTestId`, `{{literal locator}}` | `session.app.button("Pay")`, or `session.app.role(role, name)`. The whole name in its own case, not a part |
| `getByText(t)` | `session.app.role("text", t)`, or the heading, button, link or cell whose name it is |
| `a.getByRole`, `{{literal filter}}`, `first`, `nth` | Inside something with a name: `session.app.dialog("Payment").button("Pay")` |
| `click`, `hover`, `scrollIntoViewIfNeeded` | `tap()`, `hover()`, `scroll()` |
| `fill(v)`, `clear()` | `type(v)`, which replaces what is there; `type("")` |
| `press(key)`, `keyboard.press(key)` | `type("mug\n")` for Enter after typing. Else `press(key)` on an element that has the focus, or a field; `session.press(key)`: it goes to what has the focus |
| `setInputFiles(path)` | `upload("path/in/the/repository.png")` on what a person presses to pick the file. For a hidden input that is its button, or `role("text", t)` of its label |
| `dragTo(other)` | `dragTo(other)`. Firefox does not drop what has `draggable`: run that test in Chrome |
| `check`, `uncheck` | `tap()`, which turns it to the other |
| `selectOption(v)` | `choose(text)`: what the option says, not its `value` |
| `goBack`, `reload` | `session.lifecycle({ event: "back" })`; `session.open()` with the same address |
| `waitFor...`, `expect.poll`, `toPass` | Nothing if it only waited. If it checks something, write the check |
| `waitForRequest` as a check | `session.history.once({ stream: "network", method: "GET", url })`. Sent once in the whole test; `{{literal url}}` is all of the address, no patterns |
| `clock.runFor(ms)`, or a wait for a timer of the app, longer than 300 ms | `session.caller.call("{{literal clock.advance}}", { session: session.id, ms })` |
| `toBeVisible`, `toBeHidden`, `toBeEnabled`, `toBeDisabled` | The same |
| `toHaveValue(v)` | The same. For a `<select>`, what the option says, not its `value` |
| `textContent`, `isVisible`, `count`, and an `{{literal expect}}` of what they gave | The check itself, such as `toBeVisible()` |
| `not.toBeVisible`, `toHaveCount(0)` | `toBeHidden()` |
| `toHaveText(t)`, `toContainText(t)` | `toBeVisible()` on the element with the whole text, one for each part if there is markup inside |
| `toHaveTitle(t)` | `toBeVisible()` on `role("document", t)` |
| `toBeChecked` | No assertion yet. `session.tree()` has `checked` in the `states` of a node |
| `toHaveURL`, `toHaveAttribute`, `toHaveClass`, `toHaveCSS`, `evaluate` | Nothing. Check what the page shows for it. If there is nothing, say so |
| `toHaveCount(n)` | What must be there and what must not, by name |
| `page.route` of another host | `[world.fixtures.<name>]`, with `match` and `response`. For the page's own request, with `headers = { "access-control-allow-origin" = "*" }` |
| `page.route` of a service Spul runs | A fault of the kind `answer` in `[[world.overrides]]`, for that test. Its `tests` is `<package>::<title>`, or `<package>::<describe> > <title>`. For `route.abort`, the kind `drop` |
| `request.get(path)` | `session.send("<service>", { method: "GET", path })` |
| `viewport`, `locale`, `timezoneId` | `device` in `[world]`, or in an override |
| `retries`, a longer timeout | Nothing |

The clock starts on 1 January 2000. A test that compares with today's date needs
`clock.start` in `[world]`, or its own dates.

## Never

- Copy a wait, a retry, a CSS selector or a test id, or add one to find something by.
- Drop a check to get a test to pass. Name what you could not move.
- Change what the app does. A name for a control is all that a move may add.
- Let a test reach a real host, or record a tape, unless a person asked.
- Count a tool error as a pass or a fail: {{skill spul-run-tests}} says what to do.
