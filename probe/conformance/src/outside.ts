// Stands in for Spul's proxy (spec/services.md, "Requests to the
// outside"): takes requests that name their whole URL, and tunnels, in
// which it answers `https` as `api.mail.test`, with a certificate made for
// these tests. It names the request in each answer.

import { readFileSync } from "node:fs";
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import type { Socket } from "node:net";
import { fileURLToPath } from "node:url";
import { TLSSocket } from "node:tls";

const file = (name: string) => fileURLToPath(new URL(`../fixtures/outside/${name}`, import.meta.url));

/** How long the answer to a URL that ends in `/large` is. One that ends in `/never` has none, and one that ends in `/kept` leaves its connection open, and one that ends in `/reset` has its connection reset once its client, answered, writes again, as Windows has any that is closed as its client still writes. */
export const LARGE = 1_000_000;

/** A certificate no host here has: the list of a client that trusts only its own. */
export const otherCertificate = file("other.pem");

export class Proxy {
  /** What it was asked, each `METHOD url`. */
  readonly asked: string[] = [];
  /** The hosts it was asked for a tunnel to. */
  readonly tunnels: string[] = [];
  /** Why TLS failed in a tunnel. */
  readonly failed: string[] = [];
  readonly url: string;
  #server: Server;
  #sockets: Set<Socket>;

  private constructor(server: Server, sockets: Set<Socket>, port: number) {
    this.#server = server;
    this.#sockets = sockets;
    this.url = `http://127.0.0.1:${port}`;
    const tls = { isServer: true, cert: readFileSync(file("host.pem")), key: readFileSync(file("host.key")), ALPNProtocols: ["http/1.1"] };
    const origins = new WeakMap<Socket, string>();
    const raw = new WeakMap<Socket, Socket>();
    server.on("request", (req: IncomingMessage, res: ServerResponse) => {
      const asked = `${req.method} ${origins.get(req.socket) ?? ""}${req.url}`;
      this.asked.push(asked);
      if (req.url!.endsWith("/never")) return;
      if (req.url!.endsWith("/reset")) {
        const socket = raw.get(req.socket) ?? req.socket;
        // Not before: Windows drops what the client has yet to read.
        req.socket.once("data", () => socket.resetAndDestroy());
        res.writeHead(200, { "content-length": asked.length }).end(asked);
        return;
      }
      if (req.url!.endsWith("/kept")) return void res.writeHead(200, { "content-length": asked.length }).end(asked);
      res.writeHead(200, { connection: "close" }).end(req.url!.endsWith("/large") ? "x".repeat(LARGE) : asked);
    });
    server.on("connect", (req: IncomingMessage, socket: Socket) => {
      const [host, port] = req.url!.split(":");
      this.tunnels.push(req.url!);
      socket.on("error", () => {});
      socket.write("HTTP/1.1 200 OK\r\n\r\n");
      socket.once("data", (first: Buffer) => {
        socket.pause();
        socket.unshift(first);
        if (first[0] !== 0x16) {
          origins.set(socket, `http://${host}${port === "80" ? "" : `:${port}`}`);
          server.emit("connection", socket);
          socket.resume();
          return;
        }
        const secured = new TLSSocket(socket, tls);
        raw.set(secured, socket);
        secured.on("error", (e: NodeJS.ErrnoException) => this.failed.push(e.code ?? e.message));
        origins.set(secured, `https://${host}${port === "443" ? "" : `:${port}`}`);
        server.emit("connection", secured);
      });
    });
  }

  static async start(): Promise<Proxy> {
    const server = createServer();
    const sockets = new Set<Socket>();
    server.on("connection", (socket: Socket) => sockets.add(socket));
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const address = server.address();
    if (!address || typeof address === "string") throw new Error("no address");
    return new Proxy(server, sockets, address.port);
  }

  /** The variables that tell a service of it, as Spul sets them. */
  variables(): Record<string, string> {
    const here = "localhost,127.0.0.1,::1,[::1]";
    const trust = file("ca.pem");
    return {
      HTTP_PROXY: this.url,
      http_proxy: this.url,
      HTTPS_PROXY: this.url,
      https_proxy: this.url,
      NO_PROXY: here,
      no_proxy: here,
      NODE_USE_ENV_PROXY: "1",
      NODE_EXTRA_CA_CERTS: trust,
      SSL_CERT_FILE: trust,
      REQUESTS_CA_BUNDLE: trust,
      CURL_CA_BUNDLE: trust,
    };
  }

  async stop(): Promise<void> {
    for (const socket of this.#sockets) socket.destroy();
    await new Promise<void>((resolve) => this.#server.close(() => resolve()));
  }
}
