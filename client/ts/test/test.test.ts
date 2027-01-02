// `test` is what a person writes a test with: it runs in a session of its own,
// named as Spul names its result, and says what to run where there is no
// Spul to run it.
import { test as nodeTest } from "node:test";
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { test } from "../src/index.ts";

const CLIENT = pathToFileURL(join(import.meta.dirname, "../src/index.ts")).href;

/** A daemon, as the test file's process sees one: it writes down what each
 * session starts with. */
const DAEMON = `
  import { appendFileSync } from "node:fs";
  globalThis.WebSocket = class extends EventTarget {
    constructor() { super(); setTimeout(() => this.dispatchEvent(new Event("open"))); }
    send(text) {
      const { id, method, params } = JSON.parse(text);
      if (method === "session.new") appendFileSync(process.env.STARTED, JSON.stringify(params) + "\\n");
      const data = JSON.stringify({ jsonrpc: "2.0", id, result: { session: "s1", run: "r1" } });
      setTimeout(() => this.dispatchEvent(new MessageEvent("message", { data })));
    }
    close() {}
  };`;

/** What `node --test` says of `source`, a test file, with `env`, and what
 * its sessions started with. */
async function run(source: string, env: Record<string, string>, reporter = "tap"): Promise<{ code: number; out: string; started: unknown[] }> {
  const dir = await mkdtemp(join(tmpdir(), "spul-test-"));
  try {
    const [file, started] = [join(dir, "a.test.mjs"), join(dir, "started")];
    await writeFile(started, "");
    await writeFile(file, `import { describe } from "node:test";\nimport { test } from ${JSON.stringify(CLIENT)};\n${source}`);
    const ours = /^(SPUL_|NODE_TEST_CONTEXT$|NODE_OPTIONS$|npm_package_name$)/;
    const inherited = Object.entries(process.env).filter(([name]) => !ours.test(name));
    const all = { ...Object.fromEntries(inherited), ...env, STARTED: started };
    const { code, out } = await new Promise<{ code: number; out: string }>((done) => {
      execFile(process.execPath, ["--test", `--test-reporter=${reporter}`, file], { env: all }, (error, stdout) => {
        done({ code: error ? Number(error.code) : 0, out: stdout });
      });
    });
    const lines = (await readFile(started, "utf8")).split("\n").filter((line) => line);
    return { code, out, started: lines.map((line): unknown => JSON.parse(line)) };
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

const TESTS = `${DAEMON}
  test("pays", async (session) => { await session.open("http://shop/"); });
  describe("the basket", () => { test("is empty", async () => {}); });
  test("prices", { client: "none" }, async () => {});
  test("not yet", { skip: "no till" }, async () => { throw new Error("ran"); });`;

nodeTest("a test's session is named as its result is", async () => {
  const hash = `sha256:${"a".repeat(64)}`;
  const { code, out, started } = await run(TESTS, { SPUL_URL: "ws://here", SPUL_PACKAGE: "@app/shop", SPUL_DEP_HASH: hash });
  assert.equal(code, 0, out);
  assert.match(out, /# SKIP no till/);
  assert.deepEqual(started, [
    { test: "@app/shop::pays", dep_hash: hash },
    { test: "@app/shop::the basket > is empty", dep_hash: hash },
    { test: "@app/shop::prices", client: "none", dep_hash: hash },
  ]);
});

nodeTest("run by npm on a daemon of one's own, a test is named after its package", async () => {
  const { started } = await run(TESTS, { npm_package_name: "shop" });
  assert.deepEqual(started[0], { test: "shop::pays" });
});

nodeTest("a failure in the app fails the test", async () => {
  const { code, out } = await run(`${DAEMON} test("pays", async () => { throw new Error("no such button"); });`, { SPUL_URL: "ws://here" });
  assert.equal(code, 1, out);
  assert.match(out, /no such button/);
});

/** Nothing listens, wherever this machine's own daemon is. */
const NOBODY = `
  globalThis.WebSocket = class extends EventTarget {
    constructor() { super(); setTimeout(() => this.dispatchEvent(new Event("error"))); }
  };
  test("pays", async () => {});`;

nodeTest("without Spul a test fails, and says what to run", async () => {
  const { code, out } = await run(NOBODY, {});
  assert.equal(code, 1, out);
  assert.match(out, /npx spul test/);
});

nodeTest("a daemon that Spul named and that is gone is Spul's failure", async () => {
  const { code, out } = await run(NOBODY, { SPUL_URL: "ws://here" });
  assert.equal(code, 0, out);
  assert.match(out, /# TODO tool_error: error\[no-daemon\]: cannot connect to ws:\/\/here/);
});

nodeTest("an error of Spul's own is neither a pass nor a failure of the app", async () => {
  const source = `import { SpulToolError } from ${JSON.stringify(CLIENT)};
    ${DAEMON} test("pays", async () => { throw new SpulToolError("the page is busy"); });`;
  const { code, out } = await run(source, { SPUL_URL: "ws://here" });
  assert.equal(code, 0, out);
  assert.match(out, /# TODO tool_error: the page is busy/);
});

nodeTest("a test that nothing names says so", async () => {
  const { out, started } = await run(TESTS, {});
  assert.deepEqual(started[0], {});
  assert.match(out, /has no name to compare/);
});

nodeTest("a body can end with any call", () => {
  // Checked by the compiler: neither is ever run.
  const written = (): void => {
    test("taps", async (session) => session.app.button("Pay").tap());
    test("opens", { skip: undefined, client: undefined }, async (session) => session.open("http://shop/"));
  };
  assert.equal(typeof written, "function");
});

/** A daemon that finds nothing, and the reporter's view of a failure. */
const FINDS_NOTHING = DAEMON.replace(
  "const data =",
  `if (method === "act.perform") {
        const error = { code: -32004, message: "nothing matches it", data: { kind: "not_found", candidates: [], next: [] } };
        setTimeout(() => this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify({ jsonrpc: "2.0", id, error }) })));
        return;
      }
      const data =`,
);

nodeTest("an error of the daemon's says which line of the test asked", async () => {
  const source = `${FINDS_NOTHING}
  test("pays", async (session) => {
    await session.open("http://shop/");
    await session.app.button("Pay").tap(); // here
  });`;
  const { out } = await run(source, { SPUL_URL: "ws://here" });
  const lines = `\n\n${source}`.split("\n");
  assert.match(out, new RegExp(`a\\.test\\.mjs:${lines.findIndex((line) => line.includes("// here")) + 1}:`), out);
  assert.match(out, /nothing matches it/);
});

/** A reporter that says what each failed test printed, as Spul's reads it. */
const REPORTS = `data:text/javascript,${encodeURIComponent(`export default async function* (source) {
  for await (const { type, data } of source) {
    const output = data.details?.error?.cause?.spulOutput;
    if (type === "test:fail" && output !== undefined) yield JSON.stringify({ name: data.name, output }) + "\\n";
  }
}`)}`;

nodeTest("a failure carries what its test printed, and nothing another did", async () => {
  const { out } = await run(
    `${DAEMON}
    console.log("the file");
    const fails = async (name) => {
      console.log("said by", name);
      await new Promise((done) => setTimeout(done, 20));
      process.stderr.write("warned by " + name + "\\n");
      throw Object.assign(new Error("no"), { name });
    };
    const caught = (name) => async () => {
      await fails(name);
    };
    describe("at once", { concurrency: true }, () => { test("a", caught("a")); test("b", caught("b")); });
    `,
    { SPUL_URL: "ws://here" },
    REPORTS,
  );
  const printed = out.split("\n").filter((line) => line.startsWith("{")).map((line): unknown => JSON.parse(line));
  assert.deepEqual(printed, [
    { name: "a", output: "said by a\nwarned by a\n" },
    { name: "b", output: "said by b\nwarned by b\n" },
  ], out);
});
