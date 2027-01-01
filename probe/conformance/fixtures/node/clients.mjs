// A Node.js service that asks other machines through the clients that
// libraries bring, each with settings of its own. `GET /<client>?url=U`
// answers with what `U` did, or 502 with the error.

import dns from "node:dns";
import http from "node:http";
import http2 from "node:http2";
import https, { get as importedGet } from "node:https";
import { readFileSync } from "node:fs";
import net from "node:net";
import tls from "node:tls";
import { setTimeout as sleep } from "node:timers/promises";
import { Worker } from "node:worker_threads";
import { Agent, ProxyAgent, request } from "undici";
import WebSocket from "ws";

const ca = readFileSync(process.env.OTHER_CA, "utf8");

const body = (get, url, options) =>
  new Promise((resolve, reject) => {
    get(url, options, (up) => {
      let all = "";
      up.setEncoding("utf8").on("data", (c) => (all += c));
      up.on("end", () => resolve(all));
    }).on("error", reject);
  });

const connected = (socket, on = "connect") =>
  new Promise((resolve, reject) => {
    socket.on(on, () => {
      resolve(on);
      socket.destroy();
    });
    socket.on("error", reject);
  });

const givesUp = (req) =>
  new Promise((resolve, reject) => {
    req.on("timeout", () => resolve("gave up") ?? req.destroy()).on("response", () => resolve("answered")).on("error", reject);
  });

/** In a worker thread made from text. */
const work = (url, options) =>
  new Promise((resolve, reject) => {
    const code = `
      const { parentPort, workerData } = require("node:worker_threads");
      const { hostname, port } = new URL(workerData);
      const socket = require("node:net").connect(Number(port), hostname);
      socket.on("connect", () => parentPort.postMessage("connected"));
      socket.on("error", (e) => { throw e; });`;
    new Worker(code, { ...options, eval: true, workerData: url }).on("message", resolve).on("error", reject);
  });

const kept = new https.Agent({ keepAlive: true, ca });
const plain = new http.Agent({ keepAlive: true });

const clients = {
  /** As payment libraries do: an agent of their own, and a list of whom to trust. */
  agent: (url) => body(https.get, url, { agent: kept }),
  "http-agent": (url) => body(http.get, url, { agent: plain }),
  "no-agent": (url) => body(url.startsWith("https") ? https.get : http.get, url, { agent: false }),
  "ca-list": (url) => body(importedGet, url, { ca: [ca] }),
  context: (url) => body(https.get, url, { agent: new https.Agent({ secureContext: tls.createSecureContext({ ca }) }) }),
  dispatcher: async (url) => (await request(url, { dispatcher: new Agent({ connect: { ca } }) })).body.text(),
  fetch: async (url) => (await fetch(url)).text(),
  /** These two have the whole answer waiting, and its connection closed, before they read it. */
  "late-agent": async (url) => {
    const up = await new Promise((resolve, reject) => https.get(url, { agent: kept }, resolve).on("error", reject));
    let size = 0;
    for await (const chunk of up) {
      if (!size) await sleep(50);
      size += chunk.length;
    }
    return String(size);
  },
  "late-dispatcher": async (url) => {
    const { body: up } = await request(url, { dispatcher: new Agent({ connect: { ca } }) });
    await sleep(50);
    return String((await up.text()).length);
  },
  /** Says what goes wrong after its answer has come, for which few clients are ready. */
  "late-error": (url) =>
    new Promise((resolve) => {
      const asked = https.get(url, { agent: kept }, async (up) => {
        // An empty line, which no server minds: it has its answer.
        up.socket.write("\r\n");
        await sleep(50);
        up.resume().on("end", () => resolve("whole"));
      });
      asked.on("error", (error) => resolve(error.code));
    }),
  /** Agents that give up. */
  "https-timeout": (url) => givesUp(https.get(url, { agent: new https.Agent({ timeout: 100 }) })),
  "http-timeout": (url) => givesUp(http.get(url, { agent: new http.Agent({ timeout: 100 }) })),
  worker: (url) => work(url, {}),
  "worker-env": (url) => work(url, { env: { ONLY: "this" } }),
  socket: (url) => connected(net.connect({ host: new URL(url).hostname, port: Number(new URL(url).port) })),
  /** Written to before it is connected. */
  written: (url) => {
    const socket = new net.Socket().connect(Number(new URL(url).port), new URL(url).hostname);
    socket.write("EHLO shop\r\n");
    return connected(socket);
  },
  /** Heard only once a promise has settled, as a client that awaits its socket does. */
  awaited: async (url) => {
    const open = async () => {
      await new Promise((resolve) => process.nextTick(resolve));
      return net.connect({ host: new URL(url).hostname, port: Number(new URL(url).port) });
    };
    return connected(await open());
  },
  /** Connects again on the same socket, as clients of queues do. */
  again: (url) =>
    new Promise((resolve) => {
      const to = { host: new URL(url).hostname, port: Number(new URL(url).port) };
      const heard = [];
      const socket = net.connect(to);
      socket.on("error", (e) => heard.push(e.code));
      socket.on("close", () => (heard.length < 2 ? setTimeout(() => socket.connect(to), 5) : resolve(heard.join())));
    }),
  /** Looks its host up first, as clients for mail do. */
  resolved: async (url) => {
    const { hostname, port } = new URL(url);
    const [address] = await new dns.promises.Resolver().resolve4(hostname);
    const { address: same } = await dns.promises.lookup(hostname);
    if (address !== same) throw new Error(`${address} and ${same}`);
    return connected(net.connect(Number(port), address));
  },
  path: (url) => connected(tls.connect(process.platform === "win32" ? "//./pipe/nobody" : "/nobody/here", { servername: url })),
  events: (url) =>
    new Promise((resolve, reject) => {
      const heard = [];
      const { hostname, port } = new URL(url);
      const socket = tls.connect({ host: hostname, port: Number(port || 443) });
      for (const event of ["connect", "secureConnect"]) socket.on(event, () => heard.push(event));
      socket.on("secureConnect", () => resolve(heard.join()) ?? socket.destroy()).on("error", reject);
    }),
  tls: (url) => connected(tls.connect(Number(new URL(url).port), new URL(url).hostname), "secureConnect"),
  http2: (url) => connected(http2.connect(url)),
  websocket: (url) => connected(new WebSocket(url), "open"),
  /** As the `global-agent` package does: a proxy on this machine, asked for a tunnel over a plain socket, before it is connected. */
  "local-tunnel": (url) =>
    new Promise((resolve, reject) => {
      const to = `${new URL(url).hostname}:443`;
      const { hostname, port } = new URL(process.env.LOCAL_PROXY);
      const socket = net.connect(Number(port), hostname);
      socket.on("error", reject).once("data", (answer) => resolve(String(answer)) ?? socket.destroy());
      socket.write(`CONNECT ${to} HTTP/1.1\r\nHost: ${to}\r\n\r\n`);
    }),
  /** The same by an `http` client, and for a URL without TLS. */
  "local-proxy": (url) => {
    const { hostname, port } = new URL(process.env.LOCAL_PROXY);
    return body(http.get, process.env.LOCAL_PROXY, { hostname, port, path: url, agent: plain });
  },
  /** On a connection that has already asked for this machine. */
  "local-kept": async (url) => {
    const { hostname, port } = new URL(process.env.LOCAL_PROXY);
    const agent = new http.Agent({ keepAlive: true, maxSockets: 1 });
    await body(http.get, process.env.LOCAL_PROXY, { hostname, port, path: "http://localhost:4001/kept", agent });
    return body(http.get, process.env.LOCAL_PROXY, { hostname, port, path: url, agent });
  },
  /** All it has to say, at once. Says whether its callback was told too. */
  "local-ended": (url) =>
    new Promise((resolve, reject) => {
      const { hostname, port } = new URL(process.env.LOCAL_PROXY);
      const socket = net.connect(Number(port), hostname);
      socket.on("error", reject).on("data", (answer) => resolve(String(answer)));
      socket.end(`GET ${url} HTTP/1.1\r\nHost: x\r\n\r\n`);
    }),
  "local-callback": (url) =>
    new Promise((resolve, reject) => {
      const { hostname, port } = new URL(process.env.LOCAL_PROXY);
      const socket = net.connect(Number(port), hostname).on("error", () => {});
      socket.write(`GET ${url} HTTP/1.1\r\nHost: x\r\n\r\n`, (error) => (error ? reject(error) : resolve("written")));
    }),
  /** How many of three writes a wrapper put on a socket hears, as one that counts bytes does. */
  "local-wrapped": () =>
    new Promise((resolve, reject) => {
      const { hostname, port } = new URL(process.env.LOCAL_PROXY);
      const socket = net.connect(Number(port), hostname).on("error", reject);
      const { write } = socket;
      let heard = 0;
      socket.write = function (...args) {
        heard++;
        return write.apply(this, args);
      };
      for (const text of ["GET /a HTTP/1.1\r\n", "Host: x\r\n", "\r\n"]) socket.write(text);
      resolve(String(heard));
      socket.destroy();
    }),
  "local-dispatcher": async (url) => (await request(url, { dispatcher: new ProxyAgent(process.env.LOCAL_PROXY) })).body.text(),
};

http
  .createServer((req, res) => {
    const url = new URL(req.url, "http://fixture");
    clients[url.pathname.slice(1)](url.searchParams.get("url")).then(
      (text) => res.end(text),
      (e) => res.writeHead(502).end(`${e.code} ${e.message}`),
    );
  })
  .listen(Number(process.env.PORT ?? 0), "127.0.0.1", function () {
    console.log(`listening ${this.address().port}`);
  });
