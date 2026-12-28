// How long after a page's first import() from another origin Firefox sends
// network.beforeRequestSent, compared with the page's own answers.
// Needs Node.js 22 and nothing else:
//   node first-request-late.mjs <path to firefox> [starts] [at once] [warm]
// "warm" makes one request to another origin, to a port nobody listens on, first.
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

const [firefox, starts = "60", wide = "6", warm] = process.argv.slice(2);
const pause = (ms) => new Promise((done) => setTimeout(done, ms));

// The page, and modules that take 300 ms to come.
const server = createServer((request, response) => {
  if (request.url === "/") {
    response.setHeader("content-type", "text/html");
    response.end("<!doctype html><title>Page</title>");
    return;
  }
  setTimeout(() => {
    response.setHeader("content-type", "text/javascript");
    response.setHeader("access-control-allow-origin", "*");
    response.end("export default 1;");
  }, 300);
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const port = server.address().port;

let version;
const late = { own: [], other: [] };
const asked = { own: 0, other: 0 };
const errors = [];

async function once() {
  const profile = mkdtempSync(join(tmpdir(), "first-request-"));
  const args = ["-headless", "--no-remote", "--profile", profile, "--remote-debugging-port=0"];
  const browser = spawn(firefox, [...args, "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
  const gone = new Promise((done) => browser.once("exit", done));
  try {
    const url = await new Promise((done, failed) => {
      let said = "";
      browser.stderr.on("data", (data) => {
        said += data;
        const listens = /WebDriver BiDi listening on (ws\S+)/.exec(said);
        if (listens) done(listens[1]);
      });
      setTimeout(() => failed(new Error("Firefox did not start")), 60000).unref();
    });
    const socket = new WebSocket(`${url}/session`);
    await new Promise((done, failed) => ((socket.onopen = done), (socket.onerror = failed)));
    let id = 0;
    const waiting = new Map();
    const told = new Map();
    socket.onmessage = ({ data }) => {
      const message = JSON.parse(data);
      if (message.id) waiting.get(message.id)?.(message);
      else told.set(message.params.request.url, performance.now());
    };
    const send = (method, params) =>
      new Promise((done) => {
        waiting.set(++id, done);
        socket.send(JSON.stringify({ id, method, params }));
      });
    const session = await send("session.new", { capabilities: {} });
    version ??= session.result.capabilities.browserVersion;
    const tree = await send("browsingContext.getTree", { maxDepth: 0 });
    const context = tree.result.contexts[0].context;
    if (!context) throw new Error("the tab has no id (bug 2110966)");
    const evaluate = (expression) =>
      send("script.evaluate", { expression, target: { context }, awaitPromise: true });

    if (warm) await evaluate(`void fetch("http://127.0.0.1:9/").catch(() => {})`);
    await send("session.subscribe", { events: ["network.beforeRequestSent"] });
    await send("browsingContext.navigate", { context, url: `http://127.0.0.1:${port}/`, wait: "complete" });
    for (const [kind, host] of [["own", "127.0.0.1"], ["other", "localhost"]]) {
      const module = `http://${host}:${port}/${kind}.js`;
      // The page asks for the module and draws two frames. Then two more round trips.
      await evaluate(
        `import("${module}").catch(() => {});
         new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))`,
      );
      await send("storage.getCookies", {});
      await evaluate("1");
      const answered = performance.now();
      await pause(1500);
      asked[kind]++;
      const after = (told.get(module) ?? Infinity) - answered;
      if (after > 0) late[kind].push(Math.round(after));
    }
    send("browser.close", {});
  } catch (error) {
    errors.push(String(error.message ?? error));
  }
  await Promise.race([gone, pause(8000)]);
  browser.kill("SIGKILL");
  try {
    rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
  } catch {}
}

let left = Number(starts);
await Promise.all(Array.from({ length: Number(wide) }, async () => { while (left-- > 0) await once(); }));
console.log(`Firefox ${version}${warm ? ", after a first request" : ""}`);
for (const kind of ["own", "other"]) {
  console.log(`${kind} origin: ${late[kind].length} of ${asked[kind]} told late, by ms: ${late[kind].sort((a, b) => a - b).join(" ")}`);
}
if (errors.length) console.log("errors:", errors);
process.exit(0);
