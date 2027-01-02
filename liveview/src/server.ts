// Serves the live view and a read-only timelines directory over HTTP.
//
//   node liveview/dist/server.js --timelines testdata/timelines [--listen 127.0.0.1:0]
//
// Prints "listening on http://HOST:PORT/" once ready. `spul view` serves the
// live view too; the e2e suite starts this server.
import { createServer } from "node:http";
import { readFile, stat } from "node:fs/promises";
import { join, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";
import { TITLE } from "./view.ts";

const STYLE = `
:root { color-scheme: light dark; font-family: system-ui, sans-serif; }
body { margin: 0; }
header { padding: 0.5rem 1rem; border-bottom: 1px solid #8884; }
h1 { font-size: 1.25rem; margin: 0; }
.layout { display: grid; grid-template-columns: 20rem minmax(0, 1fr); gap: 1rem; padding: 1rem; }
.runs ul { list-style: none; padding: 0; margin: 0; }
.runs li { margin-bottom: 0.5rem; }
.runs h3 { font-size: 1rem; margin: 1rem 0 0.25rem; }
.runs button { max-width: 100%; text-align: left; overflow-wrap: anywhere; }
.runs time { font-size: 0.85em; opacity: 0.7; white-space: nowrap; }
.runs .earlier { margin: 0.25rem 0 0 1rem; font-size: 0.9em; }
main h2 { overflow-wrap: anywhere; }
button { font: inherit; cursor: pointer; }
button[aria-current="true"] { font-weight: bold; outline: 2px solid #2563eb; }
.outcome { display: inline-block; }
.badge, .outcome { font-size: 0.85em; padding: 0 0.4em; border-radius: 0.3em; }
.pass { background: #16a34a33; } .fail { background: #dc262633; }
.tool_error { background: #ca8a0433; } .running { background: #2563eb33; }
.streams label { margin-right: 0.75rem; }
table { border-collapse: collapse; width: 100%; margin: 0.5rem 0; }
.events td:nth-child(-n+2), .events button { white-space: nowrap; }
th, td { text-align: left; padding: 0.2rem 0.5rem; border-bottom: 1px solid #8883; vertical-align: top; }
tr.selected { background: #2563eb1a; }
tr.failed { color: #dc2626; }
.lane-scroll { overflow-x: auto; }
.lanes h4 { margin: 0.4rem 0 0.1rem; position: sticky; left: 0; width: max-content; }
.lanes ol { display: grid; list-style: none; margin: 0; padding: 2px; width: max-content; }
.lanes li { padding: 0 1px; }
.lanes button { width: 100%; padding: 0.15rem 0; border: 1px solid #8886; border-radius: 0.3em; background: #8882; color: inherit; font-size: 0.8em; }
.lanes button.traced { background: #2563eb40; border-color: #2563eb; }
.lanes button.span { border-style: dashed; }
.lanes button.later { opacity: 0.45; }
.trace ol, .trace ul { list-style: none; padding-left: 1rem; }
.trace li.selected { background: #2563eb1a; }
.tree, .tree ul { list-style: none; padding-left: 1rem; }
.states { opacity: 0.7; }
.frame { box-sizing: border-box; max-width: min(480px, 100%); border: 1px solid #8886; }
.body { background: #8881; padding: 0.5rem; overflow: auto; }
.error { color: #dc2626; padding: 0 1rem; }
@media (max-width: 45rem) {
  .layout { grid-template-columns: minmax(0, 1fr); }
  main { overflow-wrap: anywhere; }
  th, td { padding: 0.2rem; overflow-wrap: break-word; }
  .network { overflow-x: auto; }
  .network td:nth-child(3) { min-width: 12rem; }
}
`;

export function page(): string {
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${TITLE}</title>
<style>${STYLE}</style>
</head>
<body>
<div id="app"></div>
<script type="module" src="./app.js"></script>
</body>
</html>
`;
}

const TYPES: Record<string, string> = {
  ".js": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".jsonl": "application/jsonl; charset=utf-8",
};

const PAGE_CSP = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self'";
/** Blobs are recorded content: never let one run script. */
const BLOB_CSP = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

function blobType(bytes: Buffer): string {
  if (bytes.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))) return "image/png";
  if (bytes[0] === 0xff && bytes[1] === 0xd8) return "image/jpeg";
  const head = bytes.subarray(0, 256).toString("utf8");
  if (/^\s*(<\?xml[^>]*>\s*)?<svg[\s>]/.test(head)) return "image/svg+xml";
  return "application/octet-stream";
}

/** Resolves URL path segments inside a directory, or undefined if they would
 * leave it. */
function inside(dir: string, segments: string[]): string | undefined {
  if (segments.length === 0) return undefined;
  for (const s of segments) {
    if (s === "" || s === "." || s === ".." || s.includes("/") || s.includes("\\") || s.includes("\0")) return undefined;
  }
  const root = resolve(dir);
  const path = resolve(root, ...segments);
  return path.startsWith(root + sep) ? path : undefined;
}

export interface ServerOptions {
  /** The timelines directory, laid out as testdata/timelines. */
  timelines: string;
  /** The directory holding the built app (app.js and its modules). */
  assets: string;
  host?: string;
  port?: number;
}

export interface RunningServer {
  url: string;
  close(): Promise<void>;
}

export async function startServer(options: ServerOptions): Promise<RunningServer> {
  const server = createServer(async (req, res) => {
    const send = (status: number, body: string | Buffer, headers: Record<string, string> = {}) => {
      res.writeHead(status, { "x-content-type-options": "nosniff", "cache-control": "no-store", ...headers });
      res.end(body);
    };
    // Only answer for our own address, so a web page cannot read recorded
    // timelines through DNS rebinding.
    if (!allowedHosts.has((req.headers.host ?? "").toLowerCase())) return send(421, "wrong host\n");
    if (req.method !== "GET" && req.method !== "HEAD") return send(405, "read-only\n", { allow: "GET, HEAD" });

    let segments: string[];
    try {
      const path = (req.url ?? "/").split("?")[0]!;
      segments = path.split("/").slice(1).map(decodeURIComponent);
    } catch {
      return send(400, "bad path\n");
    }

    if (segments.length === 1 && segments[0] === "") {
      return send(200, page(), { "content-type": "text/html; charset=utf-8", "content-security-policy": PAGE_CSP });
    }

    let file: string | undefined;
    let isBlob = false;
    if (segments[0] === "timelines") {
      file = inside(options.timelines, segments.slice(1));
      isBlob = segments[1] === "blobs";
    } else if (segments.length === 1 && /^[\w.-]+\.js$/.test(segments[0]!)) {
      file = inside(options.assets, segments);
    }
    if (!file) return send(404, "not found\n");

    try {
      if (!(await stat(file)).isFile()) return send(404, "not found\n");
      const bytes = await readFile(file);
      if (isBlob) {
        // Blobs are content-addressed, so they never change.
        return send(200, bytes, {
          "content-type": blobType(bytes),
          "content-security-policy": BLOB_CSP,
          "cache-control": "public, max-age=31536000, immutable",
        });
      }
      const ext = /\.[a-z]+$/.exec(file)?.[0] ?? "";
      return send(200, bytes, { "content-type": TYPES[ext] ?? "application/octet-stream" });
    } catch {
      return send(404, "not found\n");
    }
  });

  const host = options.host ?? "127.0.0.1";
  const allowedHosts = new Set<string>();
  await new Promise<void>((done, fail) => {
    server.once("error", fail);
    server.listen(options.port ?? 0, host, done);
  });
  const address = server.address();
  if (address === null || typeof address === "string") throw new Error("server has no TCP address");
  const shown = host.includes(":") ? `[${host}]` : host;
  for (const name of [shown, "localhost", "127.0.0.1", "[::1]"]) allowedHosts.add(`${name}:${address.port}`.toLowerCase());
  return {
    url: `http://${shown}:${address.port}/`,
    close: () => new Promise((done, fail) => server.close((e) => (e ? fail(e) : done()))),
  };
}

/** Parses HOST:PORT, [IPv6]:PORT or a bare PORT (on 127.0.0.1). */
export function parseListen(listen: string): { host: string; port: number } {
  const match = /^(?:(\[[^\]]+\]|[^:]+):)?([^:]+)$/.exec(listen);
  const port = Number(match?.[2]);
  if (!match || !Number.isInteger(port) || port < 0 || port > 65535) throw new Error(`--listen ${listen}: expected HOST:PORT or a port`);
  return { host: (match[1] ?? "127.0.0.1").replace(/^\[|\]$/g, ""), port };
}

function parseArgs(argv: string[]): { timelines: string; host: string; port: number } {
  let timelines: string | undefined;
  let listen = "127.0.0.1:0";
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--timelines") timelines = argv[++i];
    else if (argv[i] === "--listen") listen = argv[++i] ?? listen;
    else throw new Error(`unknown argument ${argv[i]}`);
  }
  if (!timelines) throw new Error("usage: server.js --timelines DIR [--listen HOST:PORT]");
  return { timelines, ...parseListen(listen) };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { timelines, host, port } = parseArgs(process.argv.slice(2));
  const running = await startServer({ timelines, assets: join(import.meta.dirname), host, port });
  console.log(`listening on ${running.url}`);
}
