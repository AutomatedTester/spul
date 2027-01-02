// The browser entry point, run on a page and a server that are both small
// stand-ins: which run is on screen after links, clicks and slow or failed
// answers.
import { afterEach, test } from "node:test";
import assert from "node:assert/strict";
import { setImmediate as turn } from "node:timers/promises";
import { fixture } from "./helpers.ts";

class El {
  tag: string;
  text = "";
  children: El[] = [];
  attrs = new Map<string, string>();
  onclick?: () => void;
  constructor(tag: string) { this.tag = tag; }
  setAttribute(name: string, value: string): void { this.attrs.set(name, value); }
  getAttribute(name: string): string | null { return this.attrs.get(name) ?? null; }
  addEventListener(_: string, fn: () => void): void { this.onclick = fn; }
  append(...more: El[]): void { this.children.push(...more); }
  replaceChildren(...all: El[]): void { this.children = all; }
  querySelector(): null { return null; }
  querySelectorAll(): El[] { return []; }
  all(): El[] { return [this, ...this.children.flatMap((child) => child.all())]; }
  get content(): string { return this.text + this.children.map((child) => child.content).join(""); }
}

type Answer = () => Promise<Response> | Response;

/** Opens the live view at `hash`. `answers` are the server's by path, and can
 * be changed as it runs; any other path is a 404. */
async function page(hash: string, answers: Record<string, Answer>) {
  const root = new El("div");
  let followed: (() => void) | undefined;
  const location = { hash, pathname: "/" };
  Object.assign(globalThis, {
    document: {
      baseURI: "http://view.test/",
      activeElement: null,
      getElementById: () => root,
      createElement: (tag: string) => new El(tag),
      createTextNode: (text: string) => Object.assign(new El("#text"), { text }),
    },
    HTMLInputElement: class {},
    location,
    history: { replaceState: (_: unknown, __: string, url: string) => { location.hash = url.startsWith("#") ? url : ""; } },
    addEventListener: (_: string, fn: () => void) => { followed = fn; },
    fetch: async (url: string) => answers[url.replace("http://view.test/timelines/", "")]?.() ?? new Response("", { status: 404 }),
  });
  await import(`../src/app.ts?${Math.random()}`);
  const settle = async (): Promise<void> => { for (let i = 0; i < 20; i++) await turn(); };
  await settle();
  const seen = (tag: string): string[] => root.all().filter((el) => el.tag === tag).map((el) => el.content);
  return {
    location,
    settle,
    headings: () => seen("h2").slice(1),
    parts: () => seen("h3"),
    alert: () => root.all().find((el) => el.attrs.get("role") === "alert")?.content,
    follow: async (to: string) => { location.hash = to; followed?.(); await settle(); },
    click: async (name: string) => { root.all().find((el) => el.tag === "button" && el.content === name)!.onclick!(); await settle(); },
  };
}

const json = (value: unknown): Answer => () => new Response(JSON.stringify(value));

/** What a server with these sample runs answers, without comparisons. */
function serving(...ids: string[]): Record<string, Answer> {
  const answers: Record<string, Answer> = { "index.json": json({ runs: ids }) };
  for (const id of ids) {
    const { run, events } = fixture(id);
    answers[`${id}/run.json`] = json(run);
    answers[`${id}/events.jsonl`] = () => new Response(events.map((e) => JSON.stringify(e)).join("\n"));
  }
  return answers;
}

const globals = Object.getOwnPropertyDescriptors(globalThis);
afterEach(() => {
  for (const name of ["document", "HTMLInputElement", "location", "history", "addEventListener", "fetch"]) {
    const was = globals[name as keyof typeof globals] as PropertyDescriptor | undefined;
    if (was) Object.defineProperty(globalThis, name, was);
    else Reflect.deleteProperty(globalThis, name);
  }
});

test("a link opens a run that is newer than the page", async () => {
  const answers = serving("checkout-pass");
  const view = await page("", answers);
  Object.assign(answers, serving("checkout-fail", "checkout-pass"));
  await view.follow("#run=checkout-fail");
  assert.deepEqual(view.headings(), ["Run checkout-fail"]);
});

test("a link to a run that is nowhere says so, and one that could not be looked up says why", async () => {
  const answers = serving("checkout-pass");
  const view = await page("", answers);
  await view.follow("#run=gone");
  assert.equal(view.alert(), "No run named gone");
  answers["index.json"] = () => { throw new Error("the server is gone"); };
  await view.follow("#run=newer");
  assert.equal(view.alert(), "Could not load runs: the server is gone");
});
