# Coming from WebdriverIO

Move one spec file at a time. Both suites can live in one repository for as long
as you need, so there is no day on which everything has to change. To see what
Spul shows you before you move anything, [record the suite as it
is](adopting.md#record-the-suite-you-have).

Most of the work is not in the tests. It is in letting Spul start your app, and in
giving a name to the controls that only a CSS selector could find.

## Before you start

Keep these tests in WebdriverIO. Spul has nothing for them yet:

| The test | Why it stays |
| --- | --- |
| Runs in Safari, or on a phone through Appium | Spul runs web apps in Chrome, Edge and Firefox |
| Uploads a file, drags something, or presses a key by itself | There is no such action. Enter works at the end of what you type: `type("mug\n")` |
| Works inside an iframe | Spul sees the frame, and not what is in it |
| Follows a link that opens a new tab | Spul does not follow it, and in Chrome 159 the test ends with a tool error |
| Says yes to `alert`, `confirm` or `prompt` | The browser's own dialogs are dismissed. A dialog that your page draws works |
| Compares screenshots | Spul records them, and compares what the page says |
| Is written for Cucumber | Nothing runs `.feature` files. Mocha and Jasmine tests can move |
| Tests a site you do not build | A test reaches no real host unless you let it |

[What Spul does not do](limits.md) has the rest. If this is most of your suite, wait.

## Set it up

1. **Keep `npm test` for Spul.** `spul test` runs the `test` script of
   `package.json`. If that starts WebdriverIO, give it another name first:

   ```json
   "scripts": {
     "test:wdio": "wdio run wdio.conf.js"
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
   start = ["node", "server.js"]   # it has to listen on the port in PORT
   runtime = "node"
   port = 4001

   [slices.shop]
   services = ["shop"]

   [world]
   slice = "shop"
   ```

   It takes the place of `baseUrl`, and of what `onPrepare` or a service in
   `wdio.conf.js` started. A test opens the app at `http://shop/`.

3. **Give the new tests a script and a directory of their own:**

   ```json
   "test": "node --test --test-concurrency=1 \"e2e/**/*.test.ts\""
   ```

   If `test` runs your unit tests, keep them there too: `"vitest run && node --test ..."`.
   Spul runs that one script, so tests in another would be left out.

## One test, before and after

```js
// WebdriverIO
describe("shop", () => {
  before(async () => {
    await browser.url("/");
    await $("#email").setValue("ada@example.com");
    await $("#password").setValue("secret");
    await $("button[type=submit]").click();
    await $("#search").waitForDisplayed();
  });

  it("adds to the basket", async () => {
    await $('//li[.//h2[text()="Oak board"]]//button').click();
    await $(".toast").waitForDisplayed();
    await expect($(".toast")).toHaveText("Oak board added");
    await expect($(".total")).toHaveText(expect.stringContaining("£30"));
  });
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
  await expect(session.app.status().role("text", "Oak board added")).toBeVisible();
  await expect(session.app.role("text", "Total: £30")).toBeVisible();
});
```

## What is different

- **Every test starts in a new browser.** WebdriverIO keeps one session for a whole
  spec file, so a test can lean on the one before it. Here each test does its own
  setting up. Turn a `before` into a function that each test calls, as above.
- **There is no waiting.** Each line runs once the app has finished with the one
  before. Delete `waitFor...`, `waitUntil` and `pause`. Where one was the check
  itself, write the check.
- **Elements have a role and a name**, as a screen reader says them. There are no
  CSS selectors, XPath or test ids. If you used `aria/` selectors, you have the
  names already.
- **A name is the whole name**, unless you say otherwise. `"£30"` does not find
  "Total: £30", and `{ contains: "£30" }` does. Upper and lower case differ, and
  runs of spaces count as one.
- **Two matches are an error**, where `$` takes the first. Look inside something
  that has a name: `session.app.navigation("Main").link("Basket")`.
- **Time stands still** unless a test moves it. A wait of up to 300 ms, such as that
  of a search box, is run for you. The clock starts on 1 January 2000.
- **Nothing is retried.** `retries` and `specFileRetries` have no counterpart. A
  failure says what first differed from the last run that passed, once a run of
  committed files has passed.

### When a control has no name

In the example, `listitem "Oak board"` works because the app says what the card is:

```html
<li aria-label="Oak board">
```

Without it, three cards each have a button "Add to basket", and nothing tells them
apart. An icon with no text needs a name too: `<button aria-label="Empty basket">`.
These are changes to your app. They also make it work for people who use a screen
reader.

### Page objects

Keep them. A class keeps its name, its getters and its methods. Copy it to a new file for
the new tests, as the old suite still needs its own. What changes is that it takes the
session, as each test has its own:

```ts
// e2e/pages/login.ts
import type { Session } from "@spul/test";

export class LoginPage {
  readonly session: Session;

  constructor(session: Session) {
    this.session = session;
  }

  get email() {
    return this.session.app.textbox("Email");
  }

  async signIn(email: string) {
    await this.session.open("http://shop/");
    await this.email.type(email);
    await this.session.app.button("Sign in").tap();
  }
}
```

So `export default new LoginPage()` goes, and a test makes one:

```ts
test("signs in", async (session) => {
  const login = new LoginPage(session);
  await login.signIn("ada@example.com");
  await expect(session.app.heading("Products")).toBeVisible();
});
```

- **A class for a part of the page** takes an `Element` in place of a selector, and looks
  inside it: `new Card(session.app.role("listitem", "Oak board"))`.
- **A base class moves too.** If its `open(path)` called `browser.url(path)`, it now needs the
  whole address: ``session.open(`http://shop${path}`)``.
- **A method that checks something** keeps its check, with `expect` from `@spul/test`.
- **A method that gave a text** gives the element, and the test checks that. For a count,
  check by name what is there and what is not.
- **A method that picked by place**, such as the first of a list, takes a name.
- **A method that only waited** can go.

Node.js runs these files as they are, and does not read `tsconfig.json`. So a file that
worked before may not load:

| In the old file | In the new one |
| --- | --- |
| `constructor(private root: string)` | A field, set in the constructor, as above |
| `from "./pages/base"` | `from "./pages/base.ts"` |
| `import { User }`, where `User` is a type | `import { type User }` |
| `enum Size { Small = "small" }` | `const Size = { Small: "small" } as const` |
| `from "@pages/base"`, a path of `tsconfig.json` | `from "#pages/base.ts"`, with `"imports": { "#pages/*": "./e2e/pages/*" }` in `package.json` |

A result that has the name of a file, and says only "test failed", is a file that did not
load. `node e2e/basket.test.ts` says why.

## Command by command

| WebdriverIO | Spul |
| --- | --- |
| `browser.url("/basket")` | `session.open("http://shop/basket")` |
| `$("button=Pay")`, `$("aria/Pay")` | `session.app.button("Pay")` |
| Any other role | `session.app.role("combobox", "Delivery")` |
| `$(a).$(b)` | `session.app.dialog("Payment").button("Pay")` |
| `click()` | `tap()` |
| `setValue("mug")` | `type("mug")`, which replaces what was there |
| `addValue(" red")` | `type("mug red")`: the old text and the new |
| `clearValue()` | `type("")` |
| `keys("Enter")` after typing | `type("mug\n")` |
| `selectByVisibleText("Next day")` | `choose("Next day")` |
| `moveTo()`, `scrollIntoView()` | `hover()`, `scroll()` |
| `click()` on a checkbox, to tick it | `check()` or `uncheck()`, which press only if they have to |
| `browser.back()` | `session.lifecycle({ event: "back" })` |
| `browser.refresh()` | `session.reload()` |
| `waitForDisplayed()`, `waitUntil()`, `pause()` | Nothing, if it only waited. If it is what the test is about, `toBeVisible()`, or `toBeHidden()` with `reverse: true` |
| `pause(3000)`, for a timer of the app | `session.caller.call("clock.advance", { session: session.id, ms: 3000 })` |
| `expect(el).toBeDisplayed()` | `expect(el).toBeVisible()` |
| `expect(el).not.toBeDisplayed()`, `.not.toExist()` | `expect(el).toBeHidden()` |
| `expect(el).toBeEnabled()`, `.toBeDisabled()`, `.toHaveValue(v)` | The same |
| `expect(el).toHaveText("Total: £30")`, `getText()` | `toHaveText("Total: £30")` on what has a role to find it by: see below |
| `toHaveTitle("Shop")` | `expect(session.app.role("document", "Shop")).toBeVisible()` |
| `toHaveText(expect.stringContaining("£30"))` | `toHaveText({ contains: "£30" })` |
| `toBeChecked()`, or `toBeSelected()` on a checkbox or radio | `toBeChecked()`, or `toBeChecked(false)` for not |
| `toBeSelected()` on an option | `toBeSelected()` |
| `toHaveUrl("http://shop/basket")` | `expect(session).toHaveURL("/basket")`, where `*` matches any run of characters. Write it as the browser does: `/caf%C3%A9` |
| `toHaveAttribute("aria-current", "page")` | `toBeCurrent()` |
| `toHaveAttribute()` of another | `toHaveAttribute(name, value)`, or `{ contains: "part" }` for the value; `toHaveAttribute(name, false)` when it is not there |
| `toBeElementsArrayOfSize(3)`, `$$(".product").length` | `expect(session.app.role("listitem")).toHaveCount(3)`, of those a person can see. The options of a closed `<select>` are not among them |
| `browser.execute()`, `getCSSProperty()` | Nothing. Check what a person would see |
| `browser.mock(url)` | An answer in `spul.toml`: see below |
| `saveScreenshot()` | Nothing. Every step has one, in `spul view` |
| Page objects | [Page objects](#page-objects), made from the session |
| `browser.addCommand()` | A function that takes the session |

### Text

`role("text", ...)` finds text in a paragraph, a list item or a message. The text of a
heading, a button, a link or a table cell is its name, so look for that:
`session.app.heading("Products")`. Text with markup inside is in parts there:
`<p>Total: <b>£30</b></p>` is "Total:" and "£30".

`toHaveText()` checks everything an element says, with all that is in it, as
WebdriverIO's does. It is for an element that you can find without its text, such as
the only alert on the page, or a region or a list with a name:

```ts
await expect(session.app.role("alert")).toHaveText("Card declined. Try another");
await expect(session.app.role("region", "Basket")).toHaveText({ contains: "Total: £30" });
```

In a `<dl>`, the `<dt>` is the name of its `<dd>`. So a helper that looks for the value
beside a label becomes:

```ts
await expect(session.app.role("definition", "Delivery")).toHaveText("Next day");
```

A last `<dd>` with nothing but links or buttons, after another one, is taken for what
changes that value, and has no name.

A line break counts as a space, and what CSS writes in capitals is in capitals. What
is in a field is not text: check that with `toHaveValue()`. Text that is only moved
off the page counts, as a screen reader reads it, so check `toBeVisible()` too where
that matters. What an iframe shows is not part of the text around it: find an element
inside the frame.

### Order

Where a test read a list of texts, or compared places in one, check the order itself:

```ts
await expect(session.app.role("listitem")).toHaveTexts(["Ash board", "Oak board"]);
await expect(session.app.role("alert")).toComeBefore(session.app.button("Pay"));
```

`toHaveTexts()` wants a text for each match that a person can see, and no others. The
order is the page's own, in which it is read out. CSS can draw things in another.

### What should not be there

`toBeHidden()` also passes for a name that never was there, so a slip in the name
goes unseen. First check the same element with `toBeVisible()`, while it is there.

### Answers instead of `browser.mock`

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

`my-app` is the `name` in `package.json`. For a test inside a `describe`, write
`my-app::basket > says when there are no products`. A name that fits no test changes
nothing, and nothing says so. [The world](../spec/world.md) has all the
settings.

## Your reports

`spul test` prints a line for each test, with the reason when it fails.
`spul test run --selection all --json` gives the same as JSON. `spul view` shows each
step of a run, with its screenshot, network and logs.

For anything else, add a reporter of Node.js's test runner to the `test` script.
JUnit is built in. `npx spul test` then writes `junit.xml`:

```json
"test": "node --test --test-concurrency=1 --test-reporter=junit --test-reporter-destination=junit.xml \"e2e/**/*.test.ts\""
```

Allure has [a package for it](https://www.npmjs.com/package/allure-node-test). A
reporter written for WebdriverIO does not work here.

**When Spul could not tell**, these reports say that the test was skipped, and
`spul test` says `tool_error` and exits with 3. So let your CI go by what `spul test` exits
with, and not by the report alone.

## Know that a moved test works

A test that passes may check nothing. Before you delete the old one, break what it is
about in the app and run `npx spul test`. The new test has to fail, and say why. Then
put the app back.
