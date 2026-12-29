# no-browser: Spul has no browser to run in

A test or a session needed a browser, and Spul found none it can drive. This
says nothing about your app: the test did not run.

## Example

With no chromedriver on `PATH`, and `SPUL_CHROMEDRIVER` not set:

```sh
spul session new
```

## Why

Spul drives a real browser. For Chrome, it needs chromedriver as well as Chrome,
and their versions have to match. It looks for chromedriver in this order:

1. the path in `SPUL_CHROMEDRIVER`
2. `chromedriver` on `PATH`

`SPUL_BROWSER` says which browser to use: `chrome`, the default, or `firefox`.
Firefox needs no driver, only Firefox itself: the path in `SPUL_FIREFOX`, or
`firefox` on `PATH`.

On Windows, `PATH` is not enough: set the variable.

## Fix

For Chrome, install the chromedriver of your Chrome's version, from
<https://googlechromelabs.github.io/chrome-for-testing/>, and say where it is:

```sh
export SPUL_CHROMEDRIVER=/path/to/chromedriver
```

If Chrome is not where chromedriver looks for it, set `SPUL_CHROME` to it too.

For Firefox, install it and set `SPUL_FIREFOX` to its program.

A daemon that already runs (`spul up`) keeps the environment it started with.
Stop it and start it again after you set a variable.
