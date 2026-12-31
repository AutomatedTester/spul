# Coming from Cypress

`spul record` runs the Cypress suite you have in Firefox, and records it: every
command with a picture of the page after it, every request of your app and every
console message. You change nothing in the suite.

This is tried with Cypress 14.1 and 16.7.

## Record it

```sh
SPUL_BROWSER=firefox spul record -- npx cypress run --browser firefox
spul view
```

Both have to name Firefox. A path works too, as in
`--browser /opt/firefox/firefox`.

The exit code is your suite's own, or 3 when the suite passed but its recording is
missing or not complete.

## What to know

- **Only Firefox is recorded.** Cypress drives Firefox over WebDriver BiDi, which
  Spul can record. It drives Chrome, Edge and Electron, its default, in a way of its
  own. A suite that runs in those is not recorded, and `spul record` says so.
- **All spec files are in one recording**, because Cypress opens one browser for
  them. Each command says which test it is from. When one test fails, the whole
  recording is marked as failed.
- **The picture is of the page Cypress runs in**, with its list of tests beside your
  app.
- **What runs inside `cy.origin()` is one step.** The commands in it are not
  recorded one by one.
- **Spul uses its own geckodriver.** It sets `GECKODRIVER_PATH` for the suite, so to
  name a geckodriver of your own, use `SPUL_GECKODRIVER`.
- **A suite takes longer while it is recorded**, as each command waits for its
  picture.
- **A recording holds what the tests typed**, passwords included. It stays in
  `target/spul/timelines` on your machine until you delete it.
- **Nothing is held still.** The app and its clock run as they do under Cypress, so
  two recordings of one test differ.

A new version of Cypress can change how its page tells of its commands. If a
recording has requests and no steps, please report it with the version.

## Move a test to Spul

Waiting for the app by itself, saying what first differed and running only the tests
that a change reaches need the test to use Spul's own client. Those tests are in
TypeScript or JavaScript too. They find elements by role and name, where
`cy.get()` takes a CSS selector, so each is written again. Both suites can run
beside each other for as long as you need. [What Spul does not do](limits.md) says
what to leave in Cypress.
