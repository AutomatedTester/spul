# Your first test

In the directory of a web app that you can build:

```sh
npm install --save-dev spul
npx spul init
npx spul test
```

`spul init` writes:

| File | What it is for |
| --- | --- |
| `spul.toml` | How to run your app in a test. Read its comments: they name anything Spul could not work out |
| `e2e/first.test.ts` | A test of something it saw on the front page |
| `package.json` | A `test` script that runs the tests in `e2e/` |
| `.gitignore` | A line for `target/spul/`, where Spul keeps its records |
| `AGENTS.md`, `.agents/` | Rules and skills for coding agents |

Commit them all. If it wrote no test, it said why, and what to do.

## Write one that uses the app

The first test looks like this:

```ts
import { expect, test } from "spul";

test("the front page shows a heading", async (session) => {
  await session.open("http://my-app/");
  await expect(session.app.heading("Get started")).toBeVisible();
});
```

`http://my-app/` is your app inside a test. It is not on your network, and
`spul.toml` says what answers there. Add a second test, in a file of its own
such as `e2e/counter.test.ts`:

```ts
import { expect, test } from "spul";

test("a tap adds one", async (session) => {
  await session.open("http://my-app/");
  await session.app.button("Count is 0").tap();
  await expect(session.app.button("Count is 1")).toBeVisible();
});
```

- **Find things as a person does:** by what they are (`button`, `heading`,
  `link`, `textbox`, `checkbox`) and the name they show.
- **Do things to them:** `tap()`, `type("text")`, `choose("option")`, `scroll()`
  and `hover()`.
- **Never wait.** Each line runs once the app has finished with the one before.

`npx spul test` runs both. It builds the app first when a file of it changed.

## Break it

Change the app so that the button adds two, and run `npx spul test` again. The
end of the line for that test says what happened:

```text
event 19 (tree): tree.children[4].name is "Count is 2"; the baseline r-1a2c1aeb1b9p2ef1-3 had "Count is 1" at event 19
```

Spul compares the run with the last one that passed, and names the first thing
that differs. `npx spul view` shows each step of a run in your browser.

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
address, as it does outside a test.

## Next

- [Adopting Spul](adopting.md): databases, services and tests you have already.
- [The settings in full](../spec/world.md).
