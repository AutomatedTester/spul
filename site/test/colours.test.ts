import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

const css = readFileSync(join(import.meta.dirname, "..", "src", "styles", "theme.css"), "utf8");

/** The colours that a rule sets, by name. */
function colours(selector: string): Map<string, string> {
  const start = css.indexOf(`${selector} {`);
  assert.notEqual(start, -1, `theme.css has no rule for ${selector}`);
  const rule = css.slice(start, css.indexOf("}", start));
  return new Map([...rule.matchAll(/(--[\w-]+):\s*(#[0-9a-f]{6})\b/g)].map(([, name, value]) => [name!, value!]));
}

/** How much two colours differ in brightness, as WCAG 2 measures it. */
function contrast(a: string, b: string): number {
  const light = (colour: string) => {
    const [red, green, blue] = [1, 3, 5].map((at) => {
      const part = parseInt(colour.slice(at, at + 2), 16) / 255;
      return part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * red! + 0.7152 * green! + 0.0722 * blue!;
  };
  const [dark, bright] = [light(a), light(b)].sort((x, y) => x - y);
  return (bright! + 0.05) / (dark! + 0.05);
}

const dark = colours(":root");
const day = new Map([...dark, ...colours(':root[data-theme="light"]')]);
const bar = new Map([...day, ...colours(':root[data-theme="light"] header.header')]);

// What Starlight writes on what: each pair is text and its ground.
const PAIRS: [string, Map<string, string>, string, string][] = [
  ...(["white", "gray-1", "gray-2", "gray-3"] as const).flatMap((name): [string, Map<string, string>, string, string][] => [
    ["dark", dark, `--sl-color-${name}`, "--sl-color-black"],
    ["light", day, `--sl-color-${name}`, "--sl-color-black"],
  ]),
  ["dark, a link", dark, "--sl-color-accent-high", "--sl-color-black"],
  ["light, a link", day, "--sl-color-accent", "--sl-color-black"],
  ["dark, code", dark, "--sl-color-white", "--sl-color-gray-5"],
  ["light, code", day, "--sl-color-white", "--sl-color-gray-6"],
  ["dark, where you are", dark, "--sl-color-text-invert", "--sl-color-accent-high"],
  ["light, where you are", day, "--sl-color-text-invert", "--sl-color-accent"],
  ["dark, the bar", dark, "--sl-color-gray-2", "--sl-color-bg-nav"],
  ["light, the bar", bar, "--sl-color-gray-3", "--sl-color-bg-nav"],
];

const home = readFileSync(join(import.meta.dirname, "..", "src", "styles", "home.css"), "utf8");
const [homeByDay, homeByNight] = [1, 2].map(
  (at) => new Map([...home.matchAll(/(--[\w-]+): light-dark\((#[0-9a-f]{6}), (#[0-9a-f]{6})\)/g)].map((found) => [found[1]!, found[at + 1]!])),
);
for (const [text, ground] of [
  ["--ink", "--ground"],
  ["--differs", "--ground"],
  ["--ink", "--sheet"],
  ["--ink", "--typed"],
  ["--printed-ink", "--printed"],
  ["--foot-ink", "--foot"],
] as const) {
  PAIRS.push(["light, the home page", homeByDay!, text, ground], ["dark, the home page", homeByNight!, text, ground]);
}

// The live view is a program of its own, and is in the demo on this site.
const look = readFileSync(join(import.meta.dirname, "..", "..", "liveview", "src", "style.ts"), "utf8");
const [viewByDay, viewByNight] = [1, 2].map(
  (at) => new Map([...look.matchAll(/(--[\w-]+): light-dark\((#[0-9a-f]{6}), (#[0-9a-f]{6})\)/g)].map((found) => [found[1]!, found[at + 1]!])),
);
for (const [text, ground] of [
  ["--ink", "--ground"],
  ["--ink", "--bar"],
  ["--ink", "--side"],
  ["--ink", "--hover"],
  ["--ink", "--chosen"],
  ["--quiet", "--ground"],
  ["--quiet", "--side"],
  ["--differs", "--ground"],
  ["--on-film", "--film"],
  ["--on-pass", "--pass"],
  ["--on-fail", "--fail"],
  ["--on-unsure", "--unsure"],
] as const) {
  PAIRS.push(["light, the live view", viewByDay!, text, ground], ["dark, the live view", viewByNight!, text, ground]);
}

test("text stands out from what is behind it, in light and in dark", () => {
  for (const [where, set, text, ground] of PAIRS) {
    const [ink, paper] = [set.get(text), set.get(ground)];
    assert.ok(ink && paper, `${where}: the style has to set ${text} and ${ground}`);
    const ratio = contrast(ink, paper);
    assert.ok(ratio >= 4.5, `${where}: ${text} on ${ground} is ${ratio.toFixed(2)} to 1, under WCAG AA's 4.5`);
  }
});

test("the live view has the site's colours and no others", () => {
  const ours = new Set([...css.matchAll(/#[0-9a-f]{6}\b/g), ...home.matchAll(/#[0-9a-f]{6}\b/g)].map(([colour]) => colour));
  const theirs = [...look.matchAll(/#[0-9a-f]{3,8}\b/g)].map(([colour]) => colour);
  assert.ok(theirs.length > 0);
  assert.deepEqual(theirs.filter((colour) => !ours.has(colour)), []);
});
