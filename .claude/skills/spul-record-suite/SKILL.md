---
# spul:generated sha256:a085dbd31b4dac614ec5b52d4b3e5e71587ea0d1b5082a76a003f693a2c7bfeb
name: spul-record-suite
description: "Record the WebdriverIO, Selenium or Cypress tests a project has, as they are, and read what happened in the browser. Use when a person asks to try Spul on the suite they have, or why one of its tests fails."
license: Apache-2.0
---

# Record the suite a project has

Spul records each browser that the suite opens: every command, request and console
message, with pictures. A recording is for reading, in any browser: nothing is
played again. The tests stay as they are. This is not the way to run
tests written for Spul: spul-run-tests is.

## Steps

1. **Find where it opens the browser.** Look for the dependency (`webdriverio`,
   `selenium-webdriver`, `selenium`, `selenium-java`, `cypress`) and the one place
   that starts the browser: `wdio.conf.*`, or the fixture or base class that makes
   the driver. Note the command that runs one spec file, and see that it runs
   without Spul first. Playwright and Puppeteer cannot be recorded.

2. **Send it to Spul.** The next step's command sets `SPUL_WEBDRIVER_URL` for the suite. Use it
   where it is set and change nothing where it is not:

   - WebdriverIO: in `wdio.conf.*`, last in `config`, so that it wins:

     ```js
     const spul = process.env.SPUL_WEBDRIVER_URL && new URL(process.env.SPUL_WEBDRIVER_URL);
     export const config = {
       // what was there
       ...(spul && { protocol: "http", hostname: spul.hostname, port: Number(spul.port), path: "/" }),
     };
     ```

   - Selenium: a remote driver at that address, with the options it has now:
     `webdriver.Remote(command_executor=url, options=options)`,
     `builder.usingServer(url)` or `new RemoteWebDriver(url, options)`.
   - Cypress: change nothing. Its tests have to run in Firefox while they are
     recorded: Cypress drives Chrome without WebDriver, so Spul sees nothing there.

3. **Record one spec file.** Put its command after `--`:

   ```sh
   spul record -- <command>
   ```

   Spul drives Chrome. For a suite in Edge, set `SPUL_BROWSER=edge`. For one in
   Firefox, and always for Cypress, set `SPUL_BROWSER=firefox`; Cypress needs `--browser firefox` as well. It prints
   `recorded` and a run for each browser. The exit code is the suite's own, or 3
   when the suite passed and its recording is missing or not complete: then read
   what it says, and do not count the suite as recorded.

   If the suite runs on a Selenium Grid and needs the browsers there, name the Grid
   by its `http` address: `spul record --grid http://grid:4444 -- <command>`.
   Its options then choose the browser, not `SPUL_BROWSER`. Cypress cannot use one.

   If the suite ends otherwise than it did without Spul, do not blame the app yet.
   A file upload in Python fails with `se/file` where there is no Grid, unless the driver has
   `file_detector = UselessFileDetector()`. An `alert` that no test answers stays
   open, where the browser used to dismiss it.

4. **Read the recording.** Give it the run:

   ```sh
   spul timeline query --run <run> --streams '["action","network","log"]' --json
   ```

   If the answer has a `next_seq`, there is more: go on from
   there with `--from-seq`. The failure is often at the end.
   Look for the last command before the failure, and then for what the app did
   under it: a request that failed or never went out, or an error in the console.
   Events with one `cause` belong to one command.

5. **Hand it over.** Say what failed and which event shows it, what you changed in
   the suite, and that `spul view` shows the steps with their pictures.

## What a recording cannot tell

- Which test failed: when the command fails, all of its runs say `fail`. A run is a
  browser, not a test. The suite's own output has the test, and so does each
  command of Cypress.
- An error in the test's own code. If no command failed, read the suite's output.
- What differs from a run that passed. The page has no probe and the clock is real,
  so two runs are never the same. That takes tests written for Spul.

## Never

- Change what a test does, or how long it waits, to have it recorded.
- Share a recording without asking: it holds all that the tests typed, passwords too.
- Move the suite to Spul's own tests unless the person asked for that.
