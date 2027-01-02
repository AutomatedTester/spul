# Signing in

Most tests of an app start with someone who is signed in. This page says how to
sign in once, and start every test that needs it from there.

Without it, each test signs in through the page, as a person would. That always
works, and for a few tests it is all you need. With many, the time adds up.

## Save a sign-in

Write a function that signs in, and one that says whether someone is:

```ts
// tests/signed-in.ts
import { expect, type Session } from "@spul/test";

export async function signIn(session: Session) {
  await session.open("http://shop/sign-in");
  await session.app.textbox("Email").type("ada@example.com");
  await session.app.textbox("Password").type("secret");
  await session.app.button("Sign in").tap();
  await expect(session.app.heading("Hello Ada")).toBeVisible();
}

export async function stillSignedIn(session: Session) {
  await session.open("http://shop/");
  await expect(session.app.heading("Hello Ada")).toBeVisible();
}
```

Name them in `spul.toml`, and say which tests start from there:

```toml
[world.snapshots.signed-in]
setup = "tests/signed-in.ts#signIn"
check = "tests/signed-in.ts#stillSignedIn"

[[world.overrides]]
tests = "*::orders*"
snapshot = "signed-in"
```

Both paths start from the directory of `spul.toml`. `tests` is matched with the
name of the package, `::` and the name of the test, and `*` stands for any text.
Name only the tests that need it: nothing takes a snapshot away from a test again, so
one of the sign-in page itself must not match, and nor must one with no browser
(`client: "none"`), which has no page to sign in on.

A test then starts signed in:

```ts
test("orders has the last order first", async (session) => {
  await session.open("http://shop/orders");
  await expect(session.app.heading("Your orders")).toBeVisible();
});
```

Run `npx spul test`. The first test that needs the sign-in has Spul run `signIn` and then
`stillSignedIn`, each in a session of its own. The others start from what was
saved, each with its own copy, so no test sees what another did.

For a second person, such as an administrator, write a second function and a
second `[world.snapshots.<name>]`.

## What is saved

- **The browser's** cookies, local storage, session storage and IndexedDB.
- **Every database of the services** that the test runs on, if Spul starts them: all rows,
  and all keys in Redis with the time they had left.
- **The time**, if Spul starts a service. A test then starts at the time on Spul's clock where
  `signIn` stopped.

What a service keeps only in its memory is not saved, and nor are files it
wrote. Services start again for each test.

## When the check fails

```text
snapshot signed-in: its check tests/signed-in.ts#stillSignedIn failed: nothing matches {"role":"heading","name":"Hello Ada"} (a snapshot has what the databases and the browser hold, not what a service keeps in its memory)
```

The sign-in worked, and was gone once the services had started again. Most
often the server keeps its sessions in memory. `express-session` does unless you
give it a `store`. Keep them in a database that Spul starts, as the app most likely
does in production: with `connect-redis` or `connect-pg-simple`, for example.

`check` can be left out. A sign-in that was not saved then fails in each test,
with nothing to say why.

## How long it is kept

For one run of `npx spul test`. The next run signs in again, so a saved sign-in
is never older than the code it was made with. `npx spul watch` keeps it until it
stops, or until you change something it was made from: the functions, the services' code,
the migrations or the settings.

An app with no service that Spul starts has no databases to save. What the browser
holds is then kept in `target/spul` for later runs too, until the functions or the settings
change. An edit to the app alone does not make a new one, so give it a `check`: when
that fails, the next test signs in again.

`snapshot` is not only for signing in. An order that was placed, or a
basket with three things in it, is saved the same way.

## Without signing in at all

When the server keeps its sessions in a database that Spul starts, a test can have one
that nobody signed in for. Have the `migrations` or the `migrate` command in `spul.toml`
add its row, and give the browser the cookie:

```toml
[world.cookies]
sid = "a-session-for-tests"
```

The row has to be valid on Spul's clock, which starts on 1 January 2000 unless
`clock` in `[world]` says otherwise, and your app in production must not get it. A server that signs its cookies needs the
signed value here. The page where people sign in still needs a test of its own.
