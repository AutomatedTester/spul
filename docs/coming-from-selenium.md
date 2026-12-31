# Coming from Selenium

`spul record` runs the Selenium suite you have, in its own language, and records
each browser it opens: every command, request and console message, with a picture
after each page, click and typed text. You change where the suite opens its browser, and nothing else.

This is tried with Python, JavaScript and Java. Other languages can work too, as
long as the suite can use a remote WebDriver server.

## Point the suite at Spul

Spul sets `SPUL_WEBDRIVER_URL` for the command it runs. Where your suite makes its
driver, use that address when it is there. Without it nothing changes, so the
suite still runs by itself.

Python:

```python
import os
from selenium import webdriver

options = webdriver.ChromeOptions()  # your options, as they were
spul = os.environ.get("SPUL_WEBDRIVER_URL")
if spul:
    driver = webdriver.Remote(command_executor=spul, options=options)
else:
    driver = webdriver.Chrome(options=options)
```

JavaScript:

```js
const { Builder } = require("selenium-webdriver");

const builder = new Builder().forBrowser("chrome"); // your options, as they were
const spul = process.env.SPUL_WEBDRIVER_URL;
if (spul) builder.usingServer(spul);
const driver = await builder.build();
```

Java:

```java
ChromeOptions options = new ChromeOptions(); // your options, as they were
String spul = System.getenv("SPUL_WEBDRIVER_URL");
WebDriver driver = spul == null
    ? new ChromeDriver(options)
    : new RemoteWebDriver(URI.create(spul).toURL(), options);
```

If the suite already runs on a Selenium Grid, it has such a line: give it this
address in place of the Grid's. The browsers can still be [the Grid's](#on-a-selenium-grid).

## Record it

Put your own command after `--`:

```sh
spul record -- pytest
spul record -- npx mocha
spul record -- mvn test
```

Then look at what happened:

```sh
spul view
```

The exit code is your suite's own, or 3 when the suite passed but its recording is
missing or not complete. For Edge or Firefox, set `SPUL_BROWSER=edge` or
`SPUL_BROWSER=firefox`, and use that browser's options in the suite.

[Record the suite you have](adopting.md#record-the-suite-you-have) says what a
recording holds, and what it cannot tell.

## On a Selenium Grid

With `--grid`, the browsers open on your Grid, and Spul starts none itself:

```sh
spul record --grid http://grid.example:4444 -- pytest
```

The suite picks its browser as it does now, by the options it asks for, and can use
Chrome, Edge and Firefox in one run. `SPUL_BROWSER` changes nothing here. For a Grid with a
login, use `http://user:password@grid.example:4444`. The recording does not hold it. Write a
`/`, `?`, `#` or `@` in the password as `%2F`, `%3F`, `%23` or `%40`.

- **The address has to be `http`.** Spul does not reach a Grid over `https` yet, so
  not the hosted ones either.
- **The browser needs WebDriver BiDi**, which is what Spul records over. Chrome, Edge
  and Firefox have it. A session in Safari does not start.
- **The browser is on another machine**, so an app at `localhost` is not where it
  looks. That is so without Spul too.

## What is different under Spul

- **Uploading a file in Python**, without a Grid, fails with "unknown command: .../se/file". A remote
  driver in Python sends the file to a Selenium server first, and there is none.
  Turn that off after making the driver:

  ```python
  from selenium.webdriver.remote.file_detector import UselessFileDetector

  driver.file_detector = UselessFileDetector()
  ```

- **A dialog that no test answers stays open.** By itself, a browser dismisses an
  `alert` or `confirm` when the next command comes. Set `unhandledPromptBehavior`
  in your options to have it answered as it opens.
- **A driver that the suite never quits** is ended with the suite.

## Move a test to Spul

A recording shows what happened. Waiting for the app by itself, saying what first
differed and running only the tests that a change reaches need the test to use
Spul's own client. Those tests are in TypeScript or JavaScript, so a suite in
another language is written again, one test at a time. Both can run beside each other
for as long as you need. [What Spul does not do](limits.md) says what to leave where
it is.
