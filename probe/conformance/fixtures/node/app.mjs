// The conformance suite's service in Node.js. Every probe's fixture answers
// the same paths the same way (see fixtures/README.md); this one knows
// nothing of Spul beyond the probe's optional `__spulService` global.

import { randomBytes } from "node:crypto";
import http from "node:http";
import https from "node:https";
import net from "node:net";
import { readFileSync } from "node:fs";
import pg from "pg";

const declared = new Map();

/** A job on a queue, through the probe's API where it is loaded. */
function job(queue, kind, id) {
  const api = globalThis.__spulService;
  return api?.job ? api.job(queue, kind, id) : { queued() {}, cancelled() {}, run: async (fn) => fn() };
}

let pool;

/** Runs the two statements every fixture's `/query` runs, each written over several lines. */
async function query(res) {
  pool ??= new pg.Pool({ connectionString: process.env.DATABASE_URL });
  const selected = await pool.query(
    `SELECT id, name
       FROM items
      WHERE id > $1`,
    [1],
  );
  const updated = await pool.query(
    `UPDATE items
        SET name = name
      WHERE id <= $1`,
    [2],
  );
  send(res, 200, JSON.stringify({ selected: selected.rowCount, updated: updated.rowCount }), "application/json");
}

function declare(id) {
  const api = globalThis.__spulService;
  return api ? api.declare(id) : () => {};
}

function send(res, status, body, type = "text/plain") {
  res.writeHead(status, { "content-type": type });
  res.end(body);
}

/** GET `target` with fetch, or with http.get when `via` is `http`, or that with an agent and a list of whom to trust of its own when it is `own`, and answer with its body. */
function call(res, target, via) {
  if (via) {
    const secure = target.startsWith("https:");
    const own = () => (secure ? new https.Agent({ ca: readFileSync(process.env.OTHER_CA) }) : new http.Agent());
    (secure ? https : http)
      .get(target, via === "own" ? { agent: own() } : {}, (up) => {
        let body = "";
        up.setEncoding("utf8");
        up.on("data", (c) => (body += c));
        up.on("end", () => send(res, 200, body));
      })
      .on("error", (e) => send(res, 502, String(e)));
    return;
  }
  fetch(target).then(
    (up) => up.text().then((body) => send(res, 200, body)),
    (e) => send(res, 502, String(e)),
  );
}

const server = http.createServer((req, res) => {
  const url = new URL(req.url, "http://fixture");
  const q = (name) => url.searchParams.get(name) ?? "";
  switch (url.pathname) {
    case "/hello":
      return send(res, 200, "hello");
    case "/pid":
      return send(res, 200, String(process.pid));
    case "/status":
      return send(res, Number(q("code")), "status");
    case "/later":
      setTimeout(() => send(res, 200, `later ${q("ms")}`), Number(q("ms")));
      return;
    case "/now":
      return send(res, 200, JSON.stringify({ now: Date.now(), monotonic: performance.now() }), "application/json");
    case "/random":
      return send(res, 200, JSON.stringify({ random: Math.random(), bytes: randomBytes(16).toString("hex") }), "application/json");
    case "/call":
      if (req.method === "POST") {
        // The URL comes in the body, so the call starts after the body is read.
        let body = "";
        req.setEncoding("utf8");
        req.on("data", (c) => (body += c));
        req.on("end", () => call(res, body, q("via")));
        return;
      }
      return call(res, q("url"), q("via"));
    case "/connect":
      net
        .connect(Number(q("port")), q("host"), function () {
          this.destroy();
          send(res, 200, "connected");
        })
        .on("error", (e) => send(res, 502, String(e)));
      return;
    case "/declare":
      declared.set(q("id"), declare(q("id")));
      return send(res, 200, "declared");
    case "/query":
      query(res).catch((e) => send(res, 500, String(e)));
      return;
    case "/job": {
      const j = job("jobs", "send-receipt", q("id"));
      j.queued();
      send(res, 202, "queued");
      setTimeout(() => {
        if (q("cancel")) return j.cancelled();
        j.run(async () => {
          if (q("fail")) throw new Error("boom");
        }).catch(() => {});
      }, Number(q("ms")));
      return;
    }
    case "/sleep":
      pool ??= new pg.Pool({ connectionString: process.env.DATABASE_URL });
      pool.query("SELECT pg_sleep($1)", [Number(q("s"))]).then(
        () => send(res, 200, "slept"),
        (e) => send(res, 500, String(e)),
      );
      return;
    case "/end":
      declared.get(q("id"))?.();
      declared.delete(q("id"));
      return send(res, 200, "ended");
    default:
      return send(res, 404, "no such path");
  }
});

server.listen(Number(process.env.PORT ?? 0), "127.0.0.1", () => {
  console.log(`listening ${server.address().port}`);
});
