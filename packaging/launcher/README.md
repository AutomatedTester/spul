# Spul

One tool for building and testing web apps. Tests find elements by role and
name, run in a real browser, and never wait or retry: Spul answers once the
app has settled.

```sh
npm install --save-dev @spul/test
npx spul init
npx spul test
```

Spul runs tests in Chrome, or in Edge or Firefox with `SPUL_BROWSER=edge` or
`SPUL_BROWSER=firefox`. It uses the `chromedriver`, `msedgedriver` or `firefox` on
your `PATH`. Without one, [Selenium
Manager](https://www.selenium.dev/documentation/selenium_manager/) finds the
browser you have and gets the driver that matches it, or downloads both.

Needs Node.js 22.18 or newer, on Linux with glibc 2.28 or newer, macOS or
Windows. With Yarn 2 or newer, set `nodeLinker: node-modules`.

More is in the [repository]({{repository}}).
