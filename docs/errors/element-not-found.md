# element-not-found: no element has that role and name

A test acted on an element, and nothing on the page matches the role and name it
gave. The test fails.

## Example

```toml spul.toml
[world.fixtures.page]
match = { url = "http://shop.test/" }
response = { headers = { content-type = "text/html" }, body = "<button>Pay now</button>" }
```

With `spul up` running in another terminal, and the session that
`spul session new` gives:

```sh
spul session new --daemon ws://127.0.0.1:7777
spul app open --daemon ws://127.0.0.1:7777 --session s-1a2c1871722p56b3-1 --url http://shop.test/
spul act perform --daemon ws://127.0.0.1:7777 --session s-1a2c1871722p56b3-1 --intent tap --locator '{"role":"button","name":"Pay"}'
```

## Why

Spul looks once, when the page has settled, so waiting longer would not have
found it. Either the element is there under another role or name, or the page is
not in the state the test expects.

- The name has to match whole: `Pay` does not find a button called `Pay now`.
- The name is the one a screen reader says. An `aria-label` replaces the text you
  see.
- The role is what the element is, not how it looks. A link that looks like a
  button is a `link`.

## Fix

- Look at what `spul test` lists as closest on the page. Each is written as your
  test would write it, so you can paste it after `session.app.`:

  ```text
  No button is called "Pay".
  Closest on the page:
    button("Pay now")
  ```

- See what is on the page, with the role and name of each element:

  ```sh
  spul tree get --daemon ws://127.0.0.1:7777 --session <session>
  ```

- Use the role and name it lists. If the element has no name, give it one in the
  app: people who use a screen reader need it too.
- If the element is missing, look at what the page did before this. The live
  view (`spul view`) shows the run step by step.
