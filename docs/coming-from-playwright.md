# Coming from Playwright

Move one spec file at a time. Both suites can live in one repository for as long
as you need. The tests look much alike, as both find a button by its role and name.
What changes is the browser they run in, and that nothing has to wait.

## Which browsers your tests run in

Spul drives the Chrome, the Edge and the Firefox that people use, through WebDriver
BiDi, the W3C's standard for it. Playwright downloads browsers of its own. Unless you
set a `channel`, this is what each one runs, in Playwright 1.66:

| Project | Playwright runs | Spul runs |
| --- | --- | --- |
| `chromium` | [Chrome for Testing](https://playwright.dev/docs/release-notes#version-157), which Google builds. Without a window it is another program, [Chrome Headless Shell](https://developer.chrome.com/blog/chrome-headless-shell), unless you set `channel: "chromium"` | The Chrome on your machine, or Chrome for Testing if there is none. It has no window unless you add `--headed`, and is the whole browser either way |
| `firefox` | A build of the current Firefox with Playwright's patches. Its docs say that it [relies on them](https://playwright.dev/docs/browsers#firefox), and does not work with Mozilla's own | Firefox as Mozilla releases it, with `SPUL_BROWSER=firefox` |
| `webkit` | [WebKit with Playwright's patches](https://playwright.dev/docs/browsers#webkit), often newer than the one in Safari. It is not Safari | Nothing yet |

So a test can pass in Playwright and fail here because the browser is another one. To
see that before you move anything, run your suite in the browsers that Spul uses:

- **Chrome:** set `channel: "chrome"`.
- **Edge:** set `channel: "msedge"`. Spul runs it with `SPUL_BROWSER=edge`.
- **Firefox:** set `channel: "moz-firefox"`. On Linux it looks for the snap, so for any
  other Firefox set `launchOptions.executablePath` too. Playwright 1.66 has this
  channel, but its docs do not mention it, so it may change.

What fails then has nothing to do with Spul. In Chrome and Edge it is a difference
between the browsers. In Firefox it can also be Playwright, whose support for this
channel is not complete: `emulateMedia({ reducedMotion })`, for one, does nothing there.

**Safari:** Spul does not run in it yet. That needs WebDriver BiDi in WebKit, which is
[being built](https://bugs.webkit.org/show_bug.cgi?id=281932), and has no date. Until
then keep your `webkit` project in Playwright. It is no Safari, but it finds problems
that the others do not have.

## Before you start

Keep these tests in Playwright. Spul has nothing for them yet:

| The test | Why it stays |
| --- | --- |
| Runs in WebKit | Spul runs in Chrome, Edge and Firefox |
| Needs, in Firefox, a touch screen or `reducedMotion` | Spul sets these in Chrome and Edge only |
| Ticks a checkbox that the page hides with `display: none` and draws itself | Spul cannot reach it yet. For one hidden in another way, see `check()` below |
| Drags something, clicks twice, with the right button or with a key held, or drops a file on the page from outside | There is no such action |
| Picks a colour | `type()` does not set one |
| Starts with cookies, as `addCookies()` gives | Spul has no setting for it |
| Follows a link that opens a new tab, or uses two pages at once | A test has one page |
| Says yes to `alert`, `confirm` or `prompt` | The browser's own dialogs are dismissed, as Playwright does when nothing handles them. A dialog that your page draws works |
| Compares screenshots | Spul records them, and compares what the page says |
| Is written in Python, Java or C# | Tests with Spul's client are in TypeScript or JavaScript |
| Tests a site you do not build | A test reaches no real host unless you let it |

[What Spul does not do](limits.md) has the rest. If this is most of your suite, wait.
`spul record` cannot record a Playwright suite as it is.

## Set it up

1. **Keep `npm test` for Spul.** `spul test` runs the `test` script of
   `package.json`. If that starts Playwright, give it another name first:

   ```json
   "scripts": {
     "test:playwright": "playwright test"
   }
   ```

2. **Install Spul and let it look at your app:**

   ```sh
   npm install --save-dev @spul/test
   npx spul init
   ```

   If Spul knows your framework, this says in `spul.toml` how your app starts. It
   also writes a first test and the script of step 3, unless `package.json` has a
   `test` script already. For any other app, write `spul.toml` yourself. This is a
   server in Node.js:

   ```toml
   [services.shop]
   start = ["node", "server.js"]   # it listens on the port in PORT
   runtime = "node"

   [slices.shop]
   services = ["shop"]

   [world]
   slice = "shop"
   ```

   Each test has a server of its own, on a free port, so tests run [side by
   side](adopting.md#tests-run-side-by-side).

   It takes the place of `webServer` and `baseURL` in `playwright.config.ts`. A test
   opens the app at `http://shop/`.

3. **Give the new tests a script and a directory of their own**, which is not
   Playwright's `testDir`:

   ```json
   "test": "node --test \"e2e/**/*.test.ts\""
   ```

   If `test` runs your unit tests, keep them there too, and have them leave out the new
   directory: `"vitest run --exclude 'e2e/**' && node --test ..."`. Spul runs that one
   script, so tests in another would be left out. If Playwright
   looks in `e2e` already, pick another name. Its default `testMatch` takes files that
   end in `.test.ts` as well as `.spec.ts`.

## One test, before and after

```ts
// Playwright
import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.goto("/");
  await page.getByLabel("Email").fill("ada@example.com");
  await page.getByLabel("Password").fill("secret");
  await page.getByRole("button", { name: "Sign in" }).click();
});

test("adds to the basket", async ({ page }) => {
  await page.locator("li").filter({ hasText: "Oak board" }).first().getByRole("button").click();
  await expect(page.getByText("Oak board added")).toBeVisible();
  await expect(page.locator("#total")).toContainText("£30");
});
```

```ts
// Spul
import { expect, test, type Session } from "@spul/test";

async function signIn(session: Session) {
  await session.open("http://shop/");
  await session.app.textbox("Email").type("ada@example.com");
  await session.app.textbox("Password").type("secret");
  await session.app.button("Sign in").tap();
}

test("adds to the basket", async (session) => {
  await signIn(session);
  await session.app.role("listitem", "Oak board").button("Add to basket").tap();
  await expect(session.app.role("text", "Oak board added")).toBeVisible();
  await expect(session.app.role("text", "Total: £30")).toBeVisible();
});
```

## What is different

- **`test` and `expect` come from `@spul/test`.** They have the same names and are not
  the same: a test gets a `session`, and `expect` takes an element and nothing else. It has no
  `.not`. For any other value, use `node:assert`.
- **Nothing is tried again.** Playwright looks again and again until a check holds or
  its time is up. Spul acts, lets the app finish, and looks once. `expect.poll`,
  `toPass`, `retries` and longer timeouts have no counterpart. A failure says what
  first differed from the last run that passed, once a run of committed files has
  passed.
- **A name is the whole name, and its case counts.** `getByRole("button", { name: "sign" })`
  finds "Sign in" in Playwright. Here it is `button("Sign in")`, or a part of it:
  `button({ contains: "Sign" })`. Runs of spaces count as one.
- **There is no `first()`, `last()` or `nth()`.** Two matches are an error, as in
  Playwright. Look inside something that has a name:
  `session.app.navigation("Main").link("Basket")`.
- **There are no CSS selectors, XPath or test ids.** What `locator()` and `getByTestId()`
  found needs a role and a name.
- **Time stands still** unless a test moves it. A wait of up to 300 ms, such as that
  of a search box, is run for you. The clock starts on 1 January 2000.
- **Each test signs in.** Every test starts in a new browser context, as in Playwright,
  and nothing takes the place of `storageState`. Turn a `beforeEach` or a fixture of your
  own into a function that each test calls, as above.

### When a control has no name

In the example, `listitem "Oak board"` works because the app says what the card is:

```html
<li aria-label="Oak board">
```

Without it, three cards each have a button "Add to basket", and nothing tells them
apart. An icon with no text needs a name too: `<button aria-label="Empty basket">`.
A `data-testid` tells a person nothing. A name also makes the app work for people who
use a screen reader.

### Page objects

Keep them. A class keeps its name and its methods, and takes the `session` where it took
the `page`. Copy it to a new file for the new tests, as the old suite still needs its own:

```ts
// e2e/pages/shop.ts
import { test, type Element, type Session } from "@spul/test";

export class ShopPage {
  readonly session: Session;
  readonly email: Element;

  constructor(session: Session) {
    this.session = session;
    this.email = session.app.textbox("Email");
  }

  async signIn() {
    await this.session.open("http://shop/");
    await this.email.type("ada@example.com");
    await this.session.app.textbox("Password").type("secret");
    await this.session.app.button("Sign in").tap();
  }

  card(product: string) {
    return new Card(this.session.app.role("listitem", product));
  }

  total(amount: string) {
    return this.session.app.role("text", `Total: ${amount}`);
  }
}

class Card {
  readonly root: Element;

  constructor(root: Element) {
    this.root = root;
  }

  async add() {
    await this.root.button("Add to basket").tap();
  }
}
```

- **An `Element` is what a `Locator` was.** It looks for nothing until it is used, so it
  can be a field. A class for a part of the page takes one, and looks inside it.
- **A base class moves too.** If its `open(path)` called `page.goto(path)`, it now needs the
  whole address: ``session.open(`http://shop${path}`)``.
- **A method that checks something** keeps its check, with `expect` from `@spul/test`.
- **A method that gave a text** gives the element, and the test checks that. For a count,
  the test uses `toHaveCount()`.
- **A method that picked by place**, such as the first of a list, takes a name or a part of one.
- **A method that only waited** can go.

Node.js runs these files as they are, and does not read `tsconfig.json`. So a file that
worked before may not load:

| In the old file | In the new one |
| --- | --- |
| `constructor(private page: Page)` | A field, set in the constructor, as above |
| `from "./pages/base"` | `from "./pages/base.ts"` |
| `import { User }`, where `User` is a type | `import { type User }` |
| `enum Size { Small = "small" }` | `const Size = { Small: "small" } as const` |
| `from "@pages/base"`, a path of `tsconfig.json` | `from "#pages/base.ts"`, with `"imports": { "#pages/*": "./e2e/pages/*" }` in `package.json` |

A result that has the name of a file, such as `my-app::e2e/basket.test.ts`, is a file that
did not load. It says why.

A fixture that made a page object, with `test.extend`, becomes a function:

```ts
// also in e2e/pages/shop.ts
export function shopTest(name: string, body: (shop: ShopPage) => Promise<unknown>) {
  test(name, async (session) => {
    const shop = new ShopPage(session);
    await shop.signIn();
    await body(shop);
  });
}
```

```ts
// e2e/basket.test.ts
import { expect } from "@spul/test";
import { shopTest } from "./pages/shop.ts";

shopTest("adds to the basket", async (shop) => {
  await shop.card("Oak board").add();
  await expect(shop.total("£30")).toBeVisible();
});
```

## Command by command

| Playwright | Spul |
| --- | --- |
| `page.goto("/basket")` | `session.open("http://shop/basket")` |
| `getByRole("button", { name: "Pay" })` | `session.app.button("Pay")` |
| Any other role | `session.app.role("combobox", "Delivery")` |
| `getByLabel("Email")`, `getByPlaceholder("Search")` | `session.app.textbox("Email")`, or the role that it has. A placeholder is the name of a field without a label |
| `getByText("Oak board added")` | `session.app.role("text", "Oak board added")`: see below |
| `getByAltText("Our shop")` | `session.app.img("Our shop")` |
| `getByTitle("Empty basket")` | `session.app.button("Empty basket")`, if a title is all the name it has |
| `a.getByRole(...)`, `a.locator(b)` | `session.app.dialog("Payment").button("Pay")` |
| `getByRole("row").filter({ hasText: "ada@example.com" })` | `session.app.row({ contains: "ada@example.com" })`. The name of a table row is its text. A list item has none of its own: see below |
| `first()`, `nth(1)` | A name for each, and a look inside it |
| `frameLocator(...)` | Nothing: what is in an iframe is found like the rest of the page |
| `click()`, `hover()`, `scrollIntoViewIfNeeded()` | `tap()`, `hover()`, `scroll()`. A tap is for a control, such as a button or a link, and not for text: text that can be clicked needs a role and a name. A field needs no tap before `type()` |
| `fill("mug")`, `clear()` | `type("mug")`, which replaces what was there; `type("")`. A date is typed as in Playwright: `type("2026-12-31")`. So is a slider: `type("70")` |
| `press("Enter")` after typing | `type("mug\n")` |
| `locator.press("ArrowDown")`, `page.keyboard.press("Escape")` | `press("ArrowDown")` on a field, or on an element that has the focus already; `session.press("Escape")` |
| `setInputFiles("test/photo.png")` | `upload("test/photo.png")` on what a person presses to pick the file. For a hidden input that is its button, or `role("text", "Your photo")` of its label. The path starts at the root of the repository |
| `waitForEvent("download")` | `const { downloads } = await session.app.link("Export").tap()`. Each has a `name`, `bytes`, `text()` and `content()` |
| `check()`, `uncheck()` | The same. For a box that the page hides and draws itself, go to it with `session.press("Tab")`, and then `session.press("Space")` |
| `selectOption("Next day")` | `choose("Next day")`: what it says, and not its `value` |
| `page.goBack()`, `page.goForward()` | `session.lifecycle({ event: "back" })`, or `"forward"` |
| `page.reload()` | `session.open()` with the same address |
| `waitForTimeout()`, `waitForLoadState()`, `waitForURL()`, `waitForResponse()`, `waitFor()` | Nothing, if it only waited. If it is what the test is about, write the check |
| `waitForRequest(url)`, to check that it was sent | `session.history.once({ stream: "network", method: "GET", url: "http://shop/api/products" })`. It must have been sent once in the whole test, and `url` is all of the address, with no patterns |
| `page.clock.runFor(3000)` | `session.caller.call("clock.advance", { session: session.id, ms: 3000 })` |
| `page.clock.setFixedTime(...)` | `clock = { start = "2026-12-31T09:00:00Z" }` in `[world]`, for all tests or in an override for one |
| `toBeVisible()`, `toBeHidden()`, `toBeEnabled()`, `toBeDisabled()` | The same |
| `toHaveValue(v)` | The same. For a `<select>`, what the option says, and not its `value` |
| `toHaveAccessibleName(n)` | `toHaveName(n)` |
| `textContent()`, `inputValue()`, `isVisible()`, `count()`, and an `expect` of what they gave | The check itself, such as `toBeVisible()` |
| `toMatchAriaSnapshot()` | A check for each part that matters, by role and name |
| `not.toBeVisible()`, `not.toBeAttached()` | `toBeHidden()` |
| `toHaveText("Total: £30")` | `expect(session.app.role("text", "Total: £30")).toBeVisible()` |
| `toContainText("£30")` | `expect(session.app.status().role("text", { contains: "£30" })).toBeVisible()`. Look inside what the old test looked at, or the same text elsewhere on the page will do |
| `toHaveTitle("Shop")` | `expect(session.app.role("document", "Shop")).toBeVisible()` |
| `toBeChecked()`, `not.toBeChecked()` | `toBeChecked()`, `toBeChecked(false)` |
| `toHaveAttribute("aria-selected", "true")`, `toHaveAttribute("aria-current", "page")` | `toBeSelected()`, `toBeCurrent()`, each with `(false)` for not. Any value of `aria-current` will do |
| `toHaveURL()`, any other `toHaveAttribute()`, `toHaveClass()` | Nothing. Check what the page shows for it |
| `toHaveCount(3)` | The same, of what a person can see. Playwright also counts what is transparent or scrolled out of a carousel, so the number can differ |
| `page.evaluate()`, `toHaveCSS()` | Nothing. Check what a person would see |
| `page.route(url, ...)` | An answer in `spul.toml`: see below |
| `request.get("/api/products")` | `session.send("shop", { method: "GET", path: "/api/products" })` |
| `test.skip()`, `test.fixme()` | `test("adds to the basket", { skip: "why" }, ...)` |
| `test.describe()` | `describe()` from `node:test`, with Spul's `test` in it |
| `npx playwright test basket.spec.ts` | `npx spul test e2e/basket.test.ts`. It takes directories too, but no line number |
| `npx playwright test -g "adds a mug"` | `npx spul test --name "adds a mug"`: text as it is written, and not a pattern |
| `npx playwright test --last-failed` | `npx spul test --last-failed` |
| `npx playwright test --headed` | `npx spul test --headed` |
| `npx playwright test --workers 4` | `npx spul test --workers 4`. Tests in one file run in order, as Playwright's do without `fullyParallel` |
| `npx playwright test --shard 1/4` | `npx spul test --shard 1/4`, or `npx spul ci --shard 1/4`: see [Spul in CI](ci.md#sharing-the-work-between-machines) |
| `launchOptions.slowMo` | `npx spul test --headed --slow 500`, in milliseconds |
| `projects`, for two browsers | A run for each: `npx spul test`, and `SPUL_BROWSER=firefox npx spul test` |
| `viewport`, `locale`, `timezoneId` | `device = { viewport = { width = 390, height = 844 } }` in `[world]`, with `locale` and `timezone` |
| `colorScheme`, `geolocation`, `permissions`, `userAgent`, `hasTouch`, `reducedMotion` | `color_scheme`, `location`, `permissions`, `user_agent`, `touch` and `reduced_motion` in the same `device`: see below |
| `extraHTTPHeaders` | `headers = { "x-beta" = "on" }` in `[world]`. Only your own services get them |
| `context.setOffline(true)` | `session.lifecycle({ event: "offline" })`, then `"online"` |
| `playwright show-trace` | `npx spul view` |
| `page.screenshot()` | Nothing. Every step has one, in `spul view` |
| Page objects | [Page objects](#page-objects), made from the session |

### Text

`role("text", ...)` finds text in a paragraph, a list item or a message. The text of a
heading, a button, a link or a table cell is its name, so look for that:
`session.app.heading("Products")`. Text with markup inside is in parts:
`<p>Total: <b>£30</b></p>` is "Total:" and "£30", with a check for each.

### What is in a list

A list item does not take a name from its text, so `{ contains: ... }` does not find it by
that. Give it an `aria-label`, as above, or look for the text that is in it.

### A phone, dark mode or a place

What `use` gave a Playwright project or a file is in `spul.toml`, for all tests or, in an
override, for some. Spul has no list of devices, so copy what the test needs:

```toml
[[world.overrides]]
tests = "my-app::on a phone*"
device = { viewport = { width = 390, height = 844 }, touch = true, color_scheme = "dark", location = { latitude = 51.5, longitude = -0.1 }, permissions = { geolocation = "granted" } }
```

In Firefox a test with `touch` or `reduced_motion` is a tool error, so leave them out there. A
test cannot change these on its way, as `emulateMedia()` does: write one test for each.

### What should not be there

`toBeHidden()` also passes for a name that never was there, so a slip in the name
goes unseen. First check the same element with `toBeVisible()`, while it is there.

### Answers instead of `page.route`

A host that you do not run is a fixture. When the page itself asks another host, a
browser wants the header below, as it does outside a test:

```toml
[world.fixtures.rates]
match = { url = "https://api.rates.example/latest*" }
response = { json = { GBP = 1 }, headers = { "access-control-allow-origin" = "*" } }
```

A service that Spul runs answers for itself, even where a fixture matches. To put
an answer in its place for one test, use a fault:

```toml
[[world.overrides]]
tests = "my-app::says when there are no products"

[[world.overrides.faults]]
kind = "answer"
match = { url = "http://shop/api/products*" }
status = 200
json = []
```

For `route.abort()`, the fault is `kind = "drop"`, with a `match` and nothing else.

`my-app` is the `name` in `package.json`. For a test inside a `describe`, write
`my-app::basket > says when there are no products`. A name that fits no test changes
nothing, and nothing says so. [The world](../spec/world.md) has all the
settings.

## Your reports

A reporter written for Playwright does not work here. [Your
reports](coming-from-webdriverio.md#your-reports) in the WebdriverIO guide has what
does, JUnit and Allure among them, and why your CI should go by what `spul test` exits
with.

## Know that a moved test works

A test that passes may check nothing. Before you delete the old one, break what it is
about in the app and run `npx spul test`. The new test has to fail, and say why. Then
put the app back.
