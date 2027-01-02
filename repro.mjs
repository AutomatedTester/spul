// A draggable element in a cross-site iframe, dragged by WebDriver BiDi's input.performActions.
// Node.js 22, no packages: node repro.mjs /path/to/chrome /path/to/chromedriver
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { once } from "node:events";

const [chrome, chromedriver] = process.argv.slice(2);
const FRAME = `<!doctype html><body style="margin:0">
<p id=item draggable=true style="height:40px;margin:0;background:gold">Drag me</p>
<p id=box style="height:60px;margin:0;background:silver">Drop here</p>
<input id=field style="display:block;margin:0;height:40px">
<script>
  window.heard = [];
  for (const t of ["pointerdown", "pointerup", "pointercancel", "dragstart", "drop", "dragend", "keydown"])
    addEventListener(t, () => heard.push(t), true);
  box.ondragover = (e) => e.preventDefault();
</script>`;
const server = createServer((req, res) => {
  const { port } = server.address();
  res.setHeader("content-type", "text/html");
  res.end(req.url === "/frame" ? FRAME
    : `<!doctype html><iframe width=400 height=300 src="http://${req.url.slice(1)}:${port}/frame"></iframe>`);
}).listen(0, "127.0.0.1");
await once(server, "listening");

const free = createServer().listen(0, "127.0.0.1");
await once(free, "listening");
const driverPort = free.address().port;
free.close();
const driver = spawn(chromedriver, [`--port=${driverPort}`]);
await new Promise((resolve) => driver.stdout.on("data", (d) => /started successfully/.test(d) && resolve()));

async function look(name, host) {
  const args = ["--headless=new", ...(process.platform === "linux" ? ["--no-sandbox"] : [])];
  const alwaysMatch = { webSocketUrl: true, "goog:chromeOptions": { binary: chrome, args } };
  const made = await fetch(`http://127.0.0.1:${driverPort}/session`, {
    method: "POST",
    body: JSON.stringify({ capabilities: { alwaysMatch } }),
  }).then((r) => r.json());
  const { sessionId, capabilities } = made.value;
  const ws = new WebSocket(capabilities.webSocketUrl);
  await once(ws, "open");
  const waiting = new Map();
  ws.onmessage = ({ data }) => {
    const m = JSON.parse(data);
    waiting.get(m.id)?.(m);
  };
  let id = 0;
  const send = (method, params) => new Promise((resolve, reject) => {
    waiting.set(++id, (m) => (m.type === "error" ? reject(new Error(m.message)) : resolve(m.result)));
    ws.send(JSON.stringify({ id, method, params }));
  });
  const tree = async () => (await send("browsingContext.getTree", {})).contexts[0];
  const url = `http://127.0.0.1:${server.address().port}/${host}`;
  await send("browsingContext.navigate", { context: (await tree()).context, url, wait: "complete" });
  const context = (await tree()).children[0].context;

  const heard = async (step) => {
    await new Promise((r) => setTimeout(r, 2000));
    const expression = "heard.splice(0).join(' ')";
    const r = await send("script.evaluate", { expression, target: { context }, awaitPromise: false });
    console.log(`${capabilities.browserVersion} ${capabilities.platformName}, ${name} frame, ${step}: ${r.result.value || "NOTHING"}`);
  };
  const mouse = (...actions) =>
    send("input.performActions", { context, actions: [{ type: "pointer", id: "mouse", actions }] });
  const to = (x, y) => ({ type: "pointerMove", x, y, duration: 50 });
  const down = { type: "pointerDown", button: 0 };
  const up = { type: "pointerUp", button: 0 };

  await mouse(to(50, 120), down, up);
  await heard("a click");
  await mouse(to(50, 20), down, to(55, 25), to(50, 60), to(55, 65), up);
  await heard("the drag");
  await mouse(to(50, 120), down, up);
  await heard("a click after it");
  const keys = [{ type: "keyDown", value: "a" }, { type: "keyUp", value: "a" }];
  await send("input.performActions", { context, actions: [{ type: "key", id: "keys", actions: keys }] });
  await heard("a key after it");
  ws.close();
  await fetch(`http://127.0.0.1:${driverPort}/session/${sessionId}`, { method: "DELETE" });
}

try {
  await look("same-site", "127.0.0.1");
  await look("cross-site", "localhost");
} finally {
  driver.kill();
  server.close();
}
process.exit(0);
