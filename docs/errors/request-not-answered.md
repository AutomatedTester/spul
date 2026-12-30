# request-not-answered: the app asked for something nothing answers

The app sent a request, and nothing in the test's setup answers it. Spul refused
the request, so the test does not depend on a real server, and the test fails.

## Example

```toml spul.toml
[world.fixtures.page]
match = { url = "http://shop.test/" }
response = { headers = { content-type = "text/html" }, body = "<h1>Orders</h1><script>fetch('/api/orders')</script>" }
```

With `spul up` running in another terminal, and the session that
`spul session new` gives:

```sh
spul session new --daemon ws://127.0.0.1:7777
spul app open --daemon ws://127.0.0.1:7777 --session s-1a2c1871722p56b3-1 --url http://shop.test/
spul assert state --daemon ws://127.0.0.1:7777 --session s-1a2c1871722p56b3-1 --locator '{"role":"heading","name":"Orders"}' --expect '{"visible":true}'
```

## Why

Once `spul.toml` has a `[world]` table, a test reaches only what that table
lists: a fixture, a recorded answer (a tape), a service it starts, or a host it
may pass through to. The error names the method and address of each request that
matched none of them.

A common cause is an address that is close to a listed one: another port,
another method, or a path the pattern does not cover. A fixture that serves a
build's directory has no answer for a file that the last build did not write.

## Fix

- If the app should not send the request, fix the app.
- If a fixed answer will do, add a fixture:

  ```toml
  [world.fixtures.orders]
  match = { url = "http://shop.test/api/orders" }
  response = { json = [] }
  ```

- If a build's directory should answer it, build again, with `spul build`.
- If the test needs what a real server says, record a tape of it.
  [spec/world.md](https://github.com/AutomatedTester/spul/blob/trunk/spec/world.md)
  says how.
