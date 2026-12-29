# Spul

One tool for building and testing web apps. Tests find elements by role and
name, run in a real browser, and never wait or retry: Spul answers once the
app has settled.

```sh
npm install --save-dev spul
npx spul init --config
npx spul test
```

Spul uses the Chrome or Firefox you have, and gets the driver that matches it
through [Selenium Manager](https://www.selenium.dev/documentation/selenium_manager/).
Where there is no browser it downloads one. Set `SPUL_BROWSER` to `chrome` (the
default) or `firefox`.

Needs Node.js 22.18 or newer, on Linux with glibc 2.28 or newer, macOS or
Windows.

More is in the [repository](https://github.com/AutomatedTester/spul).
