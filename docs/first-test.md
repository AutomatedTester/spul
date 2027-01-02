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
  `link`, `textbox`, `checkbox`) and the name they show.
- **Do things to them:** `tap()`, `type("text")`, `choose("option")`, `scroll()`
  and `hover()`.
- **Never wait.** Each line runs once the app has finished with the one before.

`npx spul test` runs both. It builds the app first when a file of it changed.

## Run one test

While you write a test, run it alone:

```sh
npx spul test e2e/counter.test.ts        # the tests in a file, or in a directory
npx spul test --name "a tap adds one"    # each test whose name has this text in it
npx spul test --last-failed              # those that failed when they last ran
```

You can give a file and a name together. A name copied from the output of
`spul test`, such as `my-app::a tap adds one`, picks that test. If another has the
same name it runs too, so give the file as well. The app is still built first when
it changed.

This works for your other tests too: those that Node.js's own runner, Vitest,
Jest, pytest, Django, Minitest or RSpec runs.

To watch the test in the browser, add `--headed`:

```sh
npx spul test e2e/counter.test.ts --headed --slow 500
```

`--slow 500` waits half a second after each step, as Spul is otherwise too quick to
follow. The app cannot tell, as the clock that `spul.toml` gives it does not count
the wait. With `clock = { mode = "real" }` it does. Each test opens its own browser,
which closes when the test ends. Chrome also shows an empty window behind it. The page
is as wide as it is without a window, and about as high.

With `--headed`, test files run one after another unless you give `--workers`. Leave
the window in front: a page is told when its window loses the focus, and some close a
menu at that.

Before you commit, run `npx spul test`, or `npx spul test --affected` to leave out
what has passed and not changed since. A test that passes alone does not say
that the rest still do.

## Break it

Change the app so that the button adds two, and run `npx spul test` again. The
end of the line for that test says what happened:

```text
event 19 (tree): tree.children[4].name is "Count is 2"; the baseline r-1a2c1aeb1b9p2ef1-3 had "Count is 1" at event 19
```

Spul compares the run with the last one that passed, and names the first thing
that differs. To see each step, run `npx spul view`, open the address it prints,
and choose the run that the line names.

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
