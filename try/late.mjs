// node late.mjs <firefox> <rounds> <at once>: how long after import() Firefox tells of the request, for code of the page's own origin and of another.
import { spawn } from "node:child_process"; import { mkdtempSync, rmSync } from "node:fs"; import { createServer } from "node:http"; import { tmpdir } from "node:os"; import { join } from "node:path";
const [bin, rounds, wide] = [process.argv[2], +process.argv[3], +process.argv[4]];
const pause = (ms) => new Promise((r) => setTimeout(r, ms));
const server = createServer((q, r) => {
  if (q.url === "/") { r.setHeader("content-type", "text/html"); return r.end("<!doctype html><title>x</title><p>hi"); }
  setTimeout(() => { r.setHeader("content-type", "text/javascript"); r.setHeader("access-control-allow-origin", "*"); r.end("export default 1"); }, 300);
}); await new Promise((r) => server.listen(0, "127.0.0.1", r)); const port = server.address().port;
const got = {}; let version;
async function one() {
  const dir = mkdtempSync(join(tmpdir(), "fxlate-"));
  const p = spawn(bin, ["-headless", "--no-remote", "--profile", dir, "--remote-debugging-port=0", "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
  const gone = new Promise((r) => p.once("exit", r));
  try {
    const url = await new Promise((ok, no) => { let s = ""; p.stderr.on("data", (d) => { s += d; const m = /WebDriver BiDi listening on (ws\S+)/.exec(s); if (m) ok(m[1]); }); setTimeout(() => no(new Error("no start")), 60000).unref(); });
    const ws = new WebSocket(url + "/session"); await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = no; });
    let id = 0; const wait = new Map(), told = new Map();
    ws.onmessage = (m) => { const v = JSON.parse(m.data); if (v.id) wait.get(v.id)?.(v); else if (v.method === "network.beforeRequestSent") told.set(v.params.request.url, performance.now()); };
    const send = (method, params) => new Promise((r) => { wait.set(++id, r); ws.send(JSON.stringify({ id, method, params })); });
    const session = await send("session.new", { capabilities: {} }); version ??= session.result.capabilities.browserVersion;
    const context = (await send("browsingContext.getTree", { maxDepth: 0 })).result.contexts[0].context; if (!context) throw new Error("no tab id");
    await send("session.subscribe", { events: ["network.beforeRequestSent"] });
    await send("browsingContext.navigate", { context, url: `http://127.0.0.1:${port}/`, wait: "complete" });
    for (let n = 0; n < 10; n++) for (const [kind, host] of [["own", "127.0.0.1"], ["other", "localhost"]]) {
      const at = `http://${host}:${port}/${kind}${n}.js`;
      // Ask, let the page draw two frames, then ask the browser's cookie store and the page once more.
      await send("script.evaluate", { target: { context }, awaitPromise: true, expression: `import(${JSON.stringify(at)}).catch(() => {}); new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))` });
      const quiet = performance.now(); await send("storage.getCookies", {}); await send("script.evaluate", { target: { context }, awaitPromise: false, expression: "1" });
      const over = performance.now(); await pause(700);
      const key = kind + (n ? "" : " first"); (got[key] ??= []).push(told.has(at) ? told.get(at) - over : Infinity);
    }
    send("browser.close", {});
  } catch (e) { (got.errors ??= []).push(String(e.message ?? e.type ?? e)); }
  await Promise.race([gone, pause(8000)]); p.kill("SIGKILL");
  try { rmSync(dir, { recursive: true, force: true, maxRetries: 5 }); } catch {}
}
let left = rounds; await Promise.all(Array.from({ length: wide }, async () => { while (left-- > 0) await one(); }));
console.log("Firefox", version, "- ms from the last answer until the request was told, where it was told after it");
for (const [k, v] of Object.entries(got)) { if (k === "errors") { console.log(k, v); continue; } const late = v.filter((x) => x > 0).sort((a, b) => a - b); console.log(k, "asked", v.length, "late", late.length, "median", late[late.length >> 1]?.toFixed(1), "max", late.at(-1)?.toFixed(1)); }
process.exit(0);
