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

   - WebKit, touch or reduced motion in Firefox, or a site the project does not build;
   - a drag, a double or right click, a click with a key held, or a file dropped from outside;
   - a colour field, a slider that the page draws, or a checkbox hidden with `display: none`;
   - cookies from the start, a new tab, two pages at once, a yes to the browser's own `confirm`, compared
     screenshots, or Python, Java or C#: Spul's client is in TypeScript.

   Tell the person which these are, with the reason. Of the rest, start with the
   spec that needs the least set up, unless they named one.

2. **See the old spec pass.** Run it alone, in the browser that Spul uses:
   `npx playwright test <file> --project <name>`, where that project has `channel: "chrome"`, or
   `"msedge"` for Edge. If none has, add one in a copy of the config beside it, name it with
   `--config`, and delete it after. Without a channel, Playwright runs builds of its own. A test
   that passes in those and fails in Chrome has met a difference between browsers: tell the
   person. So too for one that fails now, or needs a retry: do not copy it. If it cannot run here,
   say so and go on.

3. **Let Spul start the app.** If `spul.toml` runs it already, skip this. Otherwise
   `{{command init --config}}` writes the tables for the web frameworks it knows. In a project
   without a `spul.toml` it also writes a first test and the `{{literal test}}` script, unless one
   is there. For another app, write a `[services.<name>]` with `start`, `runtime` and `port`, a
   `[slices.<name>]` that lists it, and `slice` in `[world]`. That is what `webServer` and
   `baseURL` did. Tests open the app at `http://<name>/`. Spul runs the `{{literal test}}` script
   of `package.json`. If that is Playwright, name it `test:playwright` and give `{{literal test}}`
   to the new tests: `node --test --test-concurrency=1 "e2e/**/*.test.ts"`, in a directory that is
   not Playwright's `testDir`. If it runs unit tests, keep them: put `&&` and that command after
   them, and have them leave out that directory (Vitest: `--exclude 'e2e/**'`).

4. **Read the page.** Do what the test does, one action at a time, and read the roles and names
   that are there:

   ```sh
   {{call build.run}}
   {{call session.new}}
   {{call app.open {"session": "<session>", "url": "http://shop/"}}}
   {{call tree.get {"session": "<session>"}}}
   {{call act.perform {"session": "<session>", "intent": "tap", "locator": {"role": "button", "name": "Sign in"}}}}
   ```

   A CSS selector or a test id says nothing of the name, and `getByRole` and `getByText` take a
   part of it in any case, so do not guess it from the code. If the project replays tapes, or has
   answers for one test alone, start the session with `{{param session.new test}}` set to that
   test's name. Call `{{tool session.end}}` when you know the steps.

5. **Name what has no name.** A control that the page gives no name, or several with the same one,
   such as "Remove" on each line of a basket, cannot be told apart, by a person with a screen
   reader either. Change the app: an `aria-label` on the control, or on the `li` or `section`
   around it to look inside. Change no more than the test needs, and list each change.

6. **Write the test.** Give it the old one's title, so that both can be compared:

   ```ts
   import { expect, test } from "@spul/test";

   test("adds to the basket", async (session) => {
     await signIn(session);
     await session.app.role("listitem", "Oak board").button("Add to basket").tap();
     await expect(session.app.role("text", "Total: £30")).toBeVisible();
   });
   ```

   If the project has a helper for Spul tests, use that. Page objects stay page objects: see
   below. `{{literal expect}}` takes an element, and has no `.not`: for any other value use
   `node:assert`. Each test starts afresh: what a `beforeEach` or a fixture did, it does itself,
   through a function they share. What `storageState` did, `[world.snapshots]` in `spul.toml` can: its
   `{{literal setup}}` names a function that signs in, and `{{literal snapshot}}` says which tests start from it. `toBeHidden()` passes for a name that was never
   there, so first check the same element with `toBeVisible()`, while it is.

7. **Run it.** `{{call test.run {"selection": "affected"}}}`. Each test you wrote must be in
   `{{field test.run items}}` with the outcome `{{value test.run items.outcome pass}}`. One that
   is missing is in a file that the `{{literal test}}` script does not run.

8. **See it fail.** For each test, break in the app what it is about, and run it as in step 7. It
   must be `{{value test.run items.outcome fail}}`, for that reason. If it passes, it checks less
   than the old one did: go back to step 6. Put the app back and run it once more.

9. **Hand it over.** Say for each old test: moved, or stays and why. Name every check you left out
   or made weaker, and every change to the app. Delete the old spec only if the person asked.

## Page objects

Keep them, with their names and methods: the team reads its tests by them. Copy each to a new
file, as the old suite needs its own. It takes the `{{literal session}}` in place of the `page`,
and a locator becomes an element, which looks for nothing until it is used:
`this.email = session.app.textbox("Email")`. A class for a part of the page takes an element, and
looks inside it. A fixture that made one, with `test.extend`, becomes a function that calls
`{{literal test}}` and hands it over. A base class moves too; its `open(path)` needs the whole
address: ``session.open(`http://<name>${path}`)``. A method that checks something keeps its check,
one that gave a text gives the element, and one that picked by place takes a name or a part of
one. Leave out only what did nothing but wait. Node.js runs the file as it is, without
`tsconfig.json`: write fields out, not `constructor(private page: Page)`; end imports in `.ts`;
import types with `type`; make an `enum` an object `as const`, and a path alias an entry
`#pages/*` of `imports` in `package.json`. A result with the name of a file is one that did not
load, and says why.

## Commands

| Playwright | Spul |
| --- | --- |
| `page.goto("/a")` | `session.open("http://<name>/a")` |
| `getByRole(role, { name })`, `getByLabel`, `getByPlaceholder`, `getByAltText`, `getByTitle`, `getByTestId`, `{{literal locator}}` | `session.app.button("Pay")`, or `session.app.role(role, name)`. The whole name in its own case, or `{ contains: "a part" }` |
| `getByText(t)` | `session.app.role("text", t)`, or the heading, button, link or cell whose name it is |
| `a.getByRole`, `{{literal filter}}`, `first`, `nth` | Inside something with a name: `session.app.dialog("Payment").button("Pay")`. A table row has its text for a name: `session.app.row({ contains: "ada@example.com" })`. A list item needs an `aria-label` |
| `frameLocator` | Nothing: what is in an iframe is found like the rest of the page |
| `click`, `check`, `uncheck`, `hover`, `scrollIntoViewIfNeeded` | `tap()`, `check()`, `uncheck()`, `hover()`, `scroll()`. Text and fields cannot be tapped: give text that can be clicked a role and a name, and `type` into a field. To a checkbox that the page hides and draws itself, go with `session.press("Tab")`, then `session.press("Space")` |
| `fill(v)`, `clear()`, `press(key)` | `type(v)`, which replaces what is there; `type("")`; `type("mug\n")` for Enter after typing. A date is `type("2026-12-31")`, a slider `type("70")`. `press(key)` on a field or what has the focus, `session.press(key)` wherever that is |
| `setInputFiles(path)` | `upload("path/in/the/repository.png")` on what a person presses to pick the file. For a hidden input that is its button, or `role("text", t)` of its label |
| `waitForEvent("download")` | `const { downloads } = await link.tap()`. Each has a `{{literal name}}`, `bytes`, `text()` and `content()` |
| `selectOption(v)` | `choose(text)`: what the option says, not its `value` |
| `goBack`, `reload` | `session.lifecycle({ event: "back" })`; `session.open()` with the same address |
| `waitFor...`, `expect.poll`, `toPass`, `retries`, a longer timeout | Nothing if it only waited. If it checks something, write the check |
| `waitForRequest` as a check | `session.history.once({ stream: "network", method: "GET", url })`. Sent once in the whole test; `{{literal url}}` is all of the address, no patterns |
| `clock.runFor(ms)`, or a wait for a timer of the app, longer than 300 ms | `session.caller.call("{{literal clock.advance}}", { session: session.id, ms })`. The clock starts on 1 January 2000: for a test that needs today's date, set `clock.start` in `[world]` |
| `toBeVisible`, `toBeHidden`, `toBeEnabled`, `toBeDisabled`, `toHaveValue` | The same. For a `<select>`, `toHaveValue` takes what the option says, not its `value` |
| `textContent`, `isVisible`, `count`, and an `{{literal expect}}` of what they gave | The check itself, such as `toBeVisible()` |
| `not.toBeVisible`, `toHaveCount` | `toBeHidden()`; `toHaveCount(n)`, of what a person can see: what is transparent or scrolled out of a carousel does not count |
| `toHaveText(t)`, `toContainText(t)`, `toHaveTitle(t)` | `toBeVisible()` on the element with the whole text, or on `role("text", { contains: t })` inside what the old test looked at; one for each part if there is markup inside. A title is `role("document", t)` |
| `toBeChecked`, `toHaveAttribute` of `aria-selected` or `aria-current` | `toBeChecked()`, `toBeSelected()`, `toBeCurrent()`, each with `(false)` for not |
| `toHaveURL`, any other `toHaveAttribute`, `toHaveClass`, `toHaveCSS`, `evaluate` | Nothing. Check what the page shows for it. If there is nothing, say so |
| `page.route` of another host | `[world.fixtures.<name>]`, with `match` and `response`. For the page's own request, with `headers = { "access-control-allow-origin" = "*" }` |
| `page.route` of a service Spul runs | A fault of the kind `answer` in `[[world.overrides]]`, for that test. Its `tests` is `<package>::<title>`, or `<package>::<describe> > <title>`. For `route.abort`, the kind `drop` |
| `request.get(path)` | `session.send("<service>", { method: "GET", path })` |
| `viewport`, `locale`, `timezoneId`, `colorScheme`, `geolocation`, `permissions`, `userAgent`, `hasTouch`, `reducedMotion` | `device` in `[world]`, or in an override: `viewport`, `locale`, `timezone`, `color_scheme`, `location`, `permissions`, `user_agent`, `touch`, `reduced_motion` |
| `extraHTTPHeaders`, `setOffline(true)` | `{{literal headers}}` in `[world]`, which only the project's own services get; `session.lifecycle({ event: "offline" })`, then `"online"` |

## Never

- Copy a wait, a retry, a CSS selector or a test id, or add one to find something by.
- Drop a check to get a test to pass. Name what you could not move.
- Change what the app does. A name for a control is all that a move may add.
- Let a test reach a real host, or record a tape, unless a person asked.
- Count a tool error as a pass or a fail: {{skill spul-run-tests}} says what to do.
