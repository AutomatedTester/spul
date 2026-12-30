// What the home page says, and what shows that it is true. Each statement
// names files of this repository and words in them, and a test reads them: so
// a statement cannot outlive the thing it was about.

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

export const install: Statement & { commands: string[] } = {
  says: "Install it, let it find your app, run the first test",
  commands: ["npm install --save-dev @spul/test", "npx spul init", "npx spul test"],
  shownBy: [],
  awaits: "@spul/test on npm, and `spul init` that writes a first test",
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

/** Everything the page says. */
export const statements: Statement[] = [headline, summary, showing, caption, ...steps, install, frameworks, errors, license];
