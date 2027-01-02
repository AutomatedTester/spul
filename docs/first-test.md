# Your first test

In the directory of a web app that you can build:

```sh
npm install --save-dev @spul/test
npx spul init
npx spul test
```

`spul init` writes:

| File | What it is for |
| --- | --- |
| `spul.toml` | How to run your app in a test. Read its comments: they name anything Spul could not work out |
| `e2e/first.test.ts` | A test of something it saw on the front page. The name can end in `.mts`, `.js` or `.mjs` instead |
| `package.json` | A `test` script for the tests in `e2e/`. `npx spul test` runs it: by itself, `npm test` has no browser |
| `.gitignore` | A line for `target/spul/`, where Spul keeps its records. In a directory that is not a git repository yet, add it yourself |
| `AGENTS.md`, `.agents/` | Rules and skills for coding agents |

Commit them all. If it wrote no test, it said why, and what to do.

## Write one that uses the app

The first test looks like this:

```ts
import { expect, test } from "@spul/test";

test("the front page shows a heading", async (session) => {
  await session.open("http://my-app/");
  await expect(session.app.heading("Get started")).toBeVisible();
});
```

`http://my-app/` is your app inside a test, with its own name for `my-app`. It is
not on your network, and `spul.toml` says what answers there.

Add a second test beside it, in a file whose name ends the same way. A new
React app from Vite has a button that counts, so there it could be
`e2e/counter.test.ts`:

```ts
import { expect, test } from "@spul/test";

test("a tap adds one", async (session) => {
  await session.open("http://my-app/");
  await session.app.button("Count is 0").tap();
  await expect(session.app.button("Count is 1")).toBeVisible();
});
```

- **Find things as a person does:** by what they are (`button`, `heading`,
  `link`, `textbox`, `checkbox`) and the name they show. For a part of the name,
  write `button({ contains: "Count" })`.
- **Do things to them:** `tap()`, `type("text")`, `choose("option")`, `check()`,
  `uncheck()`, `scroll()` and `hover()`. `session.reload()` loads the page again.
- **Say what should be so:** `toBeVisible()`, `toBeChecked()`, `toHaveCount(3)`
  and more on what you found, and `expect(session).toHaveURL("/cart")`.
- **Never wait.** Each line runs once the app has finished with the one before.

`npx spul test` runs both. It builds the app first when a file of it changed.

## Break it

Change the app so that the button adds two, and run `npx spul test` again. What
failed comes last:

```text
✗ fail my-app::a tap adds one
  e2e/counter.test.ts:6

  > 6 | await expect(session.app.button("Count is 1")).toBeVisible();

  No button is called "Count is 1".

  First divergence from r-1a2c1aeb1b9p2ef1-3 in run r-1a2c1b07d41p3a52-3:
    event 19 (tree): tree.children[4].name
    - was "Count is 1"
    + now "Count is 2"

  See it: npx spul view (the run is r-1a2c1b07d41p3a52-3)

more: spul explain element-not-found
test fail: 1 failed, 1 passed in 2.9 s (r-1a2c1b07d41p3a52-1)
```

Spul compares the run with the last one that passed, and names the first thing
that differs. To see each step, run `npx spul view`, open the address it prints,
and choose the run that the test names.

A test that has never passed has nothing to compare with. When it looks for
something that is not there, Spul lists what is closest on the page, as you would
write it in the test:

```text
  No button is called "Add to baskett".
  Closest on the page: 2 buttons called "Add to basket"
    listitem("Oak board").button("Add to basket")
    listitem("Mug").button("Add to basket")
```

What the test printed with `console.log` is there too. In a terminal, what failed
is red, what passed is green, and what Spul could not tell is yellow. Set `NO_COLOR=1`
to have no colours.

## When the app calls something else

A test does not reach the internet, so that it gives the same result each time.
If the page asks for an address that `spul.toml` does not name, the test fails:

```text
nothing in [world] answers GET https://api.example.com/greeting
```

Say what the answer is, at the end of `spul.toml`:

```toml
[world.fixtures.greeting]
match = { url = "https://api.example.com/greeting" }
response = { json = { text = "Hello" }, headers = { "access-control-allow-origin" = "*" } }
```

A browser needs that header to let your page read an answer from another
address, as it does outside a test. A request that sends JSON is first asked
about with `OPTIONS`, and needs `"access-control-allow-headers" = "content-type"`
as well.

## Next

- [Adopting Spul](adopting.md): databases, services and tests you have already.
- [Spul in CI](ci.md): a workflow to copy.
- [The settings in full](../spec/world.md).
