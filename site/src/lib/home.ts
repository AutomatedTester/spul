// What the home page says, and what shows that it is true. Each statement
// names files of this repository and words in them, and a test reads them: so
// a statement cannot outlive the thing it was about.

import { BRANCH, REPOSITORY } from "./repository.ts";

export interface Evidence {
  /** A file, from the repository's root. */
  file: string;
  /** What has to be in it. */
  has: string;
}

export interface Statement {
  says: string;
  shownBy: Evidence[];
  /** What has to happen before it is true. The site cannot go live with one
   * of these on it. */
  awaits?: string;
}

const CHECKOUT = "examples/checkout/suite/services.e2e.ts";
const FRAMEWORKS = "docs/frameworks.md";

const DIVERGENCE = "examples/checkout/skills/spul-read-divergence.skill.ts";

const checkout = (...words: string[]): Evidence[] => words.map((has) => ({ file: CHECKOUT, has }));

export const TITLE = "When a test fails, see the first thing that changed";
export const DESCRIPTION = "Spul builds and tests web apps and the services behind them.";

export const headline: Statement = {
  says: TITLE,
  shownBy: [
    { file: DIVERGENCE, has: "FROM discount_tiers .*: rows is 2, was 1" },
    ...checkout("a wrong total is traced to pricing and the query behind it"),
  ],
};

export const summary: Statement = {
  says: `${DESCRIPTION} It records every run, and compares one that failed with the last that passed.`,
  shownBy: [
    { file: "docs/adopting.md", has: "A timeline of every run" },
    { file: DIVERGENCE, has: '"Find what to compare it with": "the change was committed, and the suite passed before it"' },
  ],
};

export const showing: Statement = {
  says: "Now showing: web and services. Coming soon: mobile, still in make-up.",
  shownBy: [
    { file: FRAMEWORKS, has: "Frameworks for servers have a small API instead" },
    { file: "spec/platforms.md", has: "a native app's own views" },
  ],
};

/** The picture under the headline, for whoever cannot see it. */
export const PICTURE =
  "Two strips of film come off one reel side by side, then the one with red frames falls away from the one with blue frames";

export const caption: Statement = {
  says: "Blue frames are the last run that passed, red frames the one that failed. They match until pricing looks up the discount code.",
  shownBy: checkout("rows is 2, was 1"),
};

export interface Step extends Statement {
  /** Which part of the app does it. */
  who: string;
  /** What was different, where the runs are. */
  differs?: string;
}

/** One failure of the checkout app, from the test that seeds it. */
export const steps: Step[] = [
  { who: "Browser", says: "Tap “Apply code”", shownBy: checkout("checkout.applyCode().tap()") },
  { who: "Cart service", says: "Ask pricing for a quote", shownBy: checkout("because service:cart's POST http:\\/\\/pricing\\/quote") },
  { who: "Pricing service", says: "Look up the discount", differs: "2 rows, was 1", shownBy: checkout("FROM discount_tiers", "rows is 2, was 1") },
  { who: "Browser", says: "Draw the pay button", differs: "£27.36, was £25.92", shownBy: checkout('good.pay("£25.92")', 'bad.pay("£27.36")') },
];

/** For a team that has browser tests already. Nothing is played again: a
 * recording is there to be read. */
export const suite: Statement & { commands: string[] } = {
  says: "Keep the suite you have, and record it",
  commands: ["npx spul record -- pytest", "npx spul view"],
  shownBy: [
    { file: "docs/adopting.md", has: "`spul record` runs the browser tests you have, as they are" },
    { file: "docs/coming-from-selenium.md", has: "spul record -- pytest" },
  ],
};

export const recording: Statement = {
  says: "A recording shows you every command, request and console message, with pictures of the page.",
  shownBy: [
    { file: "docs/adopting.md", has: "The live view then shows each session: every command, request and console" },
    { file: "docs/coming-from-selenium.md", has: "every command, request and console message, with a picture" },
    { file: "docs/coming-from-cypress.md", has: "command with a picture of the page after it, every request of your app and every" },
  ],
};

/** What the headline promises, a recording alone does not do. */
export const compared: Statement = {
  says: "To see the first thing that changed between two runs, write the test with Spul.",
  shownBy: [
    { file: "docs/limits.md", has: "find what first differed between two runs" },
    { file: "docs/coming-from-selenium.md", has: "Both can run beside each other" },
  ],
};

export const recorded: Statement = {
  says: "Selenium and WebdriverIO suites need Spul’s address in their settings. Cypress suites need no change, and have to run in Firefox.",
  shownBy: [
    { file: "docs/adopting.md", has: "In WebdriverIO the settings are in `wdio.conf.js`" },
    { file: "docs/coming-from-selenium.md", has: "You change where the suite opens its browser, and nothing else." },
    { file: "docs/coming-from-cypress.md", has: "You change nothing in the suite." },
    { file: "docs/coming-from-cypress.md", has: "**Only Firefox is recorded.**" },
  ],
};

export const grid: Statement = {
  says: "With --grid, a Selenium suite’s browsers open on your Selenium Grid, if its address is http and not https.",
  shownBy: [
    { file: "docs/coming-from-selenium.md", has: "With `--grid`, the browsers open on your Grid, and Spul starts none itself" },
    { file: "docs/coming-from-selenium.md", has: "**The address has to be `http`.**" },
  ],
};

export const moving: Statement = {
  says: "Or move it, one spec file at a time",
  shownBy: [
    { file: "docs/coming-from-webdriverio.md", has: "Move one spec file at a time." },
    { file: "docs/coming-from-playwright.md", has: "Move one spec file at a time." },
  ],
};

/** What cannot be moved yet, and what cannot be recorded. */
export const staying: Statement = {
  says: "Each guide lists the tests that cannot move yet. A Playwright suite cannot be recorded.",
  shownBy: [
    { file: "docs/coming-from-webdriverio.md", has: "Keep these tests in WebdriverIO. Spul has nothing for them yet" },
    { file: "docs/coming-from-playwright.md", has: "Keep these tests in Playwright. Spul has nothing for them yet" },
    { file: "docs/coming-from-playwright.md", has: "`spul record` cannot record a Playwright suite as it is." },
  ],
};

/** What to read before moving a suite. */
export const movingGuides = [
  { tool: "WebdriverIO", address: "/docs/coming-from-webdriverio/" },
  { tool: "Playwright", address: "/docs/coming-from-playwright/" },
];

/** What to read before recording a suite. */
export const suiteGuides = [
  { tool: "Selenium", address: "/docs/coming-from-selenium/", part: "" },
  { tool: "WebdriverIO", address: "/docs/adopting/", part: "#record-the-suite-you-have" },
  { tool: "Cypress", address: "/docs/coming-from-cypress/", part: "" },
];

export const install: Statement & { commands: string[] } = {
  says: "Install it, let it find your app, run the first test",
  commands: ["npm install --save-dev @spul/test", "npx spul init", "npx spul test"],
  shownBy: [{ file: "docs/first-test.md", has: "A test of something it saw on the front page" }],
  awaits: "@spul/test on npm",
};

const FOUND = ["Next.js", "Nuxt", "React", "Vue", "Angular", "Rails", "Django", "FastAPI"];

export const frameworks: Statement = {
  says: `CI tests it on apps in ${FOUND.slice(0, -1).join(", ")} and ${FOUND.at(-1)}, in Chrome and Firefox, on Linux and Windows.`,
  shownBy: [
    ...FOUND.map((name) => ({ file: FRAMEWORKS, has: `| ${name} |` })),
    { file: FRAMEWORKS, has: "| Linux, Chrome | Linux, Firefox | Windows, Chrome | Windows, Firefox |" },
  ],
};

/** What Spul prints for the example in docs/errors/missing-fixture.md, where
 * the fixture is named cdn and its directory public/cdn. */
export const errors: Statement & { output: string } = {
  says: "Each error code comes with a cause and a fix",
  output: [
    "$ spul test",
    "error[missing-fixture]: spul.toml: the directory fixture cdn serves, public/cdn, does not exist",
    "  more: spul explain missing-fixture",
  ].join("\n"),
  shownBy: [
    { file: "crates/spul/tests/explain.rs", has: '["## Example", "## Why", "## Fix"]' },
    { file: "crates/spul/tests/explain.rs", has: "example_gives(ErrorCode::MissingFixture" },
    { file: "crates/spul/src/client.rs", has: '"\\n  more: spul explain {code}"' },
    { file: "crates/spul-build/src/world.rs", has: '"directory fixture {name} serves, {dir}"' },
    { file: "crates/spul-build/src/world.rs", has: '"spul.toml: the {what}, does not exist"' },
    { file: "docs/errors/missing-fixture.md", has: 'response = { dir = "site" }' },
  ],
};

export const license: Statement = {
  says: "Spul is open source, Apache 2.0",
  shownBy: [{ file: "LICENSE", has: "Apache License" }],
};

/** What a team reads before it takes on a tool: pages of the site, and files of
 * the repository. */
export const careful = {
  pages: [
    { says: "What Spul sends", address: "/docs/telemetry/" },
    { says: "Versions", address: "/docs/versions/" },
  ],
  files: [
    { says: "Security", address: `${REPOSITORY}/blob/${BRANCH}/SECURITY.md` },
    { says: "Changelog", address: `${REPOSITORY}/blob/${BRANCH}/CHANGELOG.md` },
  ],
};

/** Everything the page says. */
export const statements: Statement[] = [headline, summary, showing, caption, ...steps, suite, recording, recorded, grid, moving, compared, staying, install, frameworks, errors, license];
