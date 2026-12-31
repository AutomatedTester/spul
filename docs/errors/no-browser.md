# no-browser: Spul has no browser to run in

A test or a session needed a browser. Spul found none that it can drive, and
could not download one. This says nothing about your app: the test did not run.

## Example

With no chromedriver on `PATH`, `SPUL_CHROMEDRIVER` not set, and no Selenium
Manager:

```sh
spul session new
```

## Why

Spul drives a real browser. `SPUL_BROWSER` says which: `chrome`, the default,
`edge` or `firefox`. Chrome also needs chromedriver, and Edge msedgedriver, of the
same version. Spul looks in this order:

1. The variables: `SPUL_CHROMEDRIVER` for Chrome, `SPUL_EDGEDRIVER` for Edge,
   `SPUL_FIREFOX` for Firefox.
2. `chromedriver`, `msedgedriver` or `firefox`, on `PATH`.
3. Selenium Manager, which finds the browser that is installed and downloads what
   is missing. Spul uses the one at `SE_MANAGER_PATH`, or the one in the npm
   package `@selenium/manager`, where Spul was installed with npm.

So this error means that Selenium Manager is not there, or that it failed. The
message says which. The usual reason for a failure is that this machine cannot
reach the network, or that a proxy or firewall stops the download.

## Fix

- If Selenium Manager could not download, check the network and run the command
  again. What it downloads is kept, so this is needed only once.
- If Selenium Manager is not there, as with a Spul built from source, get one
  from the npm package `@selenium/manager` and set `SE_MANAGER_PATH` to its
  program.
- Or install the browser yourself, and say where it is. For Chrome, install the
  chromedriver of your Chrome's version too, from
  <https://googlechromelabs.github.io/chrome-for-testing/>:

  ```sh
  export SPUL_CHROMEDRIVER=/path/to/chromedriver
  export SPUL_CHROME=/path/to/chrome
  ```

  `SPUL_CHROME` is needed only when Chrome is not where chromedriver looks for
  it. For Edge, set `SPUL_EDGEDRIVER` and `SPUL_EDGE`; the driver is at
  <https://developer.microsoft.com/microsoft-edge/tools/webdriver/>. For Firefox,
  set `SPUL_FIREFOX`.

A daemon that already runs (`spul up`) keeps the environment it started with.
Stop it and start it again after you set a variable.
