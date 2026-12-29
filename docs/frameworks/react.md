# React with Vite

Spul serves the build of a React app as a static host does, in front of your
real back end or of answers you write down. [The table](../frameworks.md) says
which versions CI tests, and where. The app it tests is [a
shop](../../examples/shop-react/) on React Router and TanStack Query.

## What `spul init` writes

`spul init --config` adds this to `spul.toml` for that shop:

```toml
[world.fixtures.shop-react]
match = { url = "http://shop-react/*" }
response = { dir = "dist", fallback = "index.html", except = ["/api/*"] }
```

- **`dir`** is where Vite writes the build. Spul reads `build.outDir` and `base`
  from your configuration, when they are written there as plain text.
- **`fallback`** answers an address that the app routes itself, such as
  `/basket`.
- **`except`** has the paths that Vite's development server sends to a back end.

## What to add

- **The back end.** When one run of `spul init` finds the app, one service, and a
  proxy in the app's development server, it serves the build on that service's
  address, so that the app and `/api` are one site. Otherwise put the service's name
  in `url` yourself. The shop's back end is declared elsewhere, so there it is done
  by hand:

  ```toml
  [world]
  slice = "checkout"

  [world.fixtures.shop-react]
  match = { url = "http://cart/*" }
  response = { dir = "examples/shop-react/dist", fallback = "index.html", except = ["/api/*"] }
  ```

  `cart` is a service in the slice `checkout`. What is in `except` goes on to it.
- **No back end here?** Say what answers instead:

  ```toml
  [world.fixtures.products]
  match = { url = "http://shop-react/api/products" }
  response = { json = { products = [] } }
  ```

  [Tapes](../../spec/world.md#tapes) record the answers of a real one.

## What Spul follows

- **Moving between screens.** Spul answers a tap once the next screen's code has
  loaded and run, and its requests have been answered.
- **Back and forward**, with `session.lifecycle({ event: "back" })`.
- **Short waits.** A wait of up to 300 ms, such as that of a search box until the
  typing stops, is over before Spul answers. For a longer one, a test moves the
  clock, or you raise `clock.soon_ms` (1000 at most).

## Test one component

Spul can mount a component alone, in a real browser. The shop's order summary is
declared so:

```toml
[components.order-summary]
module = "examples/shop-react/src/components/Totals.tsx"
export = "Totals"
harness = "react"
css = ["examples/shop-react/src/index.css"]
tests = ["examples/shop/stacks/react/order-summary.component.ts"]
```

[Components](../../spec/components.md) has the rest, such as how to give it a
router or a store.

## Good to know

A variable that starts with `VITE_` is written into the build. Set it when you
run `spul build`.

React Router's framework mode and Remix have servers of their own.
`spul init` leaves them out, and CI does not test them.
