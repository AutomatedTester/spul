# Angular

Spul serves the build of an Angular app as a static host does, in front of your
real back end or of answers you write down. [The table](../frameworks.md) says
which versions CI tests, and where. The app it tests is [a
shop](../../examples/shop-angular/) on Angular Material and signals. A [second,
small one](../../examples/shop/stacks/angular/zone/) uses zone.js.

## What `spul init` writes

`spul init --config` adds this to `spul.toml` for that shop:

```toml
[world.fixtures.shop-angular]
match = { url = "http://shop-angular/*" }
response = { dir = "dist/shop-angular/browser", fallback = "index.html", except = ["/api/*"] }
```

- **`dir`** comes from `angular.json`. A workspace with several applications gets a
  fixture for each.
- **`fallback`** answers an address that the app routes itself, such as
  `/basket`.
- **`except`** has the paths in the `proxyConfig` of `ng serve`.

## What to add

- **The back end.** When one run of `spul init` finds the app, one service, and a
  proxy in the app's development server, it serves the build on that service's
  address, so that the app and `/api` are one site. Otherwise put the service's name
  in `url` yourself. The shop's back end is declared elsewhere, so there it is done
  by hand:

  ```toml
  [world]
  slice = "checkout"

  [world.fixtures.shop-angular]
  match = { url = "http://cart/*" }
  response = { dir = "examples/shop-angular/dist/shop-angular/browser", fallback = "index.html", except = ["/api/*"] }
  ```

  `cart` is a service in the slice `checkout`. What is in `except` goes on to it.
- **No back end here?** Say what answers instead:

  ```toml
  [world.fixtures.products]
  match = { url = "http://shop-angular/api/products" }
  response = { json = { products = [] } }
  ```

  [Tapes](../../spec/world.md#tapes) record the answers of a real one.

## What Spul follows

- **Moving between screens.** Spul answers a tap once the next screen's code has
  loaded and run, and its requests have been answered.
- **Back and forward**, with `session.lifecycle({ event: "back" })`.
- **RxJS waits**, such as the `debounceTime` of a search box, when they are 300 ms
  or shorter.
- **Apps with zone.js and without it.**

## Test one component

Spul can mount a component alone, in a real browser. The shop's order summary is
declared so:

```toml
[components.order-summary]
module = "examples/shop-angular/src/app/shared/order-summary.ts"
export = "OrderSummary"
harness = "angular"
tests = ["examples/shop/stacks/angular/order-summary.component.ts"]
```

[Components](../../spec/components.md) has the rest, such as how to give it a
router or a store.

## Good to know

- **Server-side rendering is not run.** Spul serves such an app's browser files
  alone, and `spul init` says so in a comment.
- **An Nx workspace without an `angular.json`** is named, and gets no tables. Write
  the fixture above by hand.
