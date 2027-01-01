// What the service asks of other machines (spec/services.md, "Requests to
// the outside"). Spul answers for them at an HTTP proxy, and variables tell
// Node.js's own clients of it. Clients that are given their own agent, or
// their own list of whom to trust, do not heed those, and Node.js before
// 22.21 has no client that does. So here every TLS connection to another
// machine is made in a tunnel through the proxy, as is every connection of
// an `http` agent, and Spul's certificate is trusted wherever a list is
// given. Any other connection to another machine is refused, and Spul told.

import http from "node:http";
import net from "node:net";
import { readFileSync } from "node:fs";
import { Duplex } from "node:stream";
import tls from "node:tls";
import { fileURLToPath } from "node:url";
import workerThreads, { SHARE_ENV, type WorkerOptions } from "node:worker_threads";
import { installNames, named } from "./names.ts";

/** How the service reaches other machines, from its variables. */
export interface Outside {
  proxy: { host: string; port: number };
  /** Spul's certificate, as PEM. */
  certificate: string | undefined;
}

/** Node.js's own, not the virtual clock's. */
const later = setImmediate;

/** Tells Spul of a connection that was refused. */
export type Blocked = (host: string, port: number) => void;

/** `undefined` in an open world, where nothing is refused, and where nothing answers for other machines. */
export function outsideOf(env: NodeJS.ProcessEnv): Outside | undefined {
  if (env.SPUL_OUTSIDE === "open" || !env.HTTPS_PROXY) return undefined;
  const url = new URL(env.HTTPS_PROXY);
  let certificate: string | undefined;
  try {
    // Spul's is the first in its file.
    const all = readFileSync(env.NODE_EXTRA_CA_CERTS ?? "", "utf8");
    certificate = /-----BEGIN CERTIFICATE-----[^-]+-----END CERTIFICATE-----/.exec(all)?.[0];
  } catch {
    // Node.js itself warns of a file it cannot read.
  }
  return { proxy: { host: url.hostname, port: Number(url.port) }, certificate };
}

/** Whether a host is this machine, whose services Spul knows by other means. */
export function isHere(host: string): boolean {
  const name = host.toLowerCase().replace(/^\[|\]$/g, "").replace(/^::ffff:(?=\d+\.)/, "");
  return name === "localhost" || name.endsWith(".localhost") || name === "::1" || name === "::" || name === "0.0.0.0" || (net.isIPv4(name) && name.startsWith("127."));
}

/** TLS services that speak first, so no request in a tunnel would ever name one: mail, and file transfer. */
const SPEAKS_FIRST = new Set([465, 990, 993, 995, 2465]);

type Opened = (error: Error | null, socket?: net.Socket) => void;

/** Asks the proxy, to which `socket` is connected, for a tunnel, after which the socket is at the start of what the host says. */
function askTunnel(socket: net.Socket, host: string, port: number, done: (error: Error | null) => void): void {
  const to = `${net.isIPv6(host) ? `[${host}]` : host}:${port}`;
  let head = Buffer.alloc(0);
  const settle = (error: Error | null) => {
    socket.off("data", onData).off("error", settle).off("close", onClose);
    done(error);
  };
  const onClose = () => settle(new Error(`Spul's proxy closed the connection to ${to}`));
  const onData = (chunk: Buffer) => {
    head = Buffer.concat([head, chunk]);
    const end = head.indexOf("\r\n\r\n");
    if (end < 0) return;
    const status = head.subarray(0, head.indexOf("\r\n")).toString("latin1");
    socket.pause();
    const rest = head.subarray(end + 4);
    if (rest.length) socket.unshift(rest);
    // It flows once somebody listens, as a new socket does.
    (socket as { readableFlowing: boolean | null }).readableFlowing = null;
    settle(/^HTTP\/1\.[01] 200\b/.test(status) ? null : new Error(`Spul's proxy answered ${status} for ${to}`));
  };
  socket.on("data", onData).on("error", settle).on("close", onClose);
  socket.write(`CONNECT ${to} HTTP/1.1\r\nHost: ${to}\r\n\r\n`);
}

function openTunnel(outside: Outside, host: string, port: number, done: Opened): net.Socket {
  const socket = net.connect(outside.proxy);
  askTunnel(socket, host, port, (error) => {
    if (error) socket.destroy();
    done(error, error ? undefined : socket);
  });
  return socket;
}

/** A tunnel that can be written to before it is open, as what TLS runs over. */
class Tunnel extends Duplex {
  #raw: net.Socket;
  #open: net.Socket | undefined;
  #waiting: ((socket: net.Socket) => void) | undefined;
  /** The proxy closes each connection after its answer. What was read of it by then is still to come, and what is written after that goes nowhere. */
  #ended = false;

  constructor(outside: Outside, host: string, port: number, opened: () => void) {
    super();
    this.#raw = openTunnel(outside, host, port, (error, socket) => {
      if (error || !socket) return void this.destroy(error ?? undefined);
      this.#open = socket;
      opened();
      socket.on("data", (chunk) => {
        if (!this.push(chunk)) socket.pause();
      });
      const end = () => {
        if (this.#ended) return;
        this.#ended = true;
        this.push(null);
      };
      socket.on("end", end);
      // A proxy that closes as its client still writes resets the connection.
      // An answer cut short is still that: its client sees it end too soon.
      socket.on("error", end);
      socket.on("close", end);
      this.#waiting?.(socket);
    });
  }

  #with(what: (socket: net.Socket) => void): void {
    if (this.#open) what(this.#open);
    else this.#waiting = what;
  }

  override _read(): void {
    this.#open?.resume();
  }
  override _write(chunk: Buffer, _encoding: BufferEncoding, done: (error?: Error | null) => void): void {
    this.#with((socket) => {
      if (this.#ended) done();
      else socket.write(chunk, (e) => done(this.#ended ? null : e));
    });
  }
  override _final(done: (error?: Error | null) => void): void {
    this.#with((socket) => (this.#ended ? done() : socket.end(() => done())));
  }
  override _destroy(error: Error | null, done: (error?: Error | null) => void): void {
    this.#raw.destroy();
    done(error);
  }
  /** Whether it keeps the process running. */
  hold(on: boolean): void {
    if (on) this.#raw.ref();
    else this.#raw.unref();
  }
}

/** `ca` as an option of TLS, with Spul's certificate in it. With none given, Node.js trusts the file its variable names. */
function trusting<T extends tls.SecureContextOptions>(options: T, certificate: string | undefined): T {
  if (!certificate || !options.ca) return options;
  const given = Array.isArray(options.ca) ? options.ca : [options.ca];
  return given.includes(certificate) ? options : { ...options, ca: [...given, certificate] };
}

type Listener = () => void;

/** Sends every client's requests through the proxy, and refuses the other connections. */
export function installOutside(outside: Outside, blocked: Blocked): void {
  const { certificate } = outside;
  installWorkers();
  installNames();

  const createSecureContext = tls.createSecureContext;
  tls.createSecureContext = (options) => createSecureContext(options && trusting(options, certificate));

  const connectTls = tls.connect as (...args: unknown[]) => tls.TLSSocket;
  tls.connect = function (...args: unknown[]): tls.TLSSocket {
    const given = args.find((arg) => arg !== null && typeof arg === "object") as tls.ConnectionOptions | undefined;
    const options = trusting({ ...given }, certificate);
    const at = typeof args[0] === "object" ? options : destination(args);
    // A path on this machine, or what Node.js itself refuses.
    if (!at || options.path || options.socket || !isPort(at.port)) return connectTls(...args.map((arg) => (arg === given ? options : arg)));
    const [host, port] = [named(at.host ?? "localhost"), Number(at.port)];
    Object.assign(options, { host: at.host ?? "localhost", port });
    const listener = args.findLast((arg) => typeof arg === "function");
    if (isHere(host) || SPEAKS_FIRST.has(port)) return connectTls(options, listener);
    let secured: tls.TLSSocket | undefined = undefined;
    const tunnel = new Tunnel(outside, host, port, () => secured?.emit("connect"));
    secured = connectTls({ ...options, socket: tunnel }, listener);
    return as(secured, tunnel, options.timeout);
  } as typeof tls.connect;

  type Create = (this: http.Agent, options: net.NetConnectOpts & { proxyEnv?: unknown }, done: Opened) => unknown;
  const agent = http.Agent.prototype as unknown as { createConnection: Create };
  const createConnection = agent.createConnection;
  agent.createConnection = function (options, done) {
    const { host: at = "localhost", port, timeout } = options as net.TcpNetConnectOpts;
    const host = named(at);
    const path = (options as { path?: string | null; socketPath?: string }).socketPath;
    // One that has the variables asks the proxy itself.
    const itself = (this as unknown as { options?: { proxyEnv?: unknown } }).options?.proxyEnv;
    if (itself || path || typeof done !== "function" || isHere(host)) return createConnection.call(this, options, done);
    openTunnel(outside, host, Number(port), (error, socket) => {
      if (timeout) socket?.setTimeout(timeout);
      done(error, socket);
    });
    return undefined;
  };

  const connect = net.Socket.prototype.connect as (...args: unknown[]) => net.Socket;
  net.Socket.prototype.connect = function (this: net.Socket, ...args: unknown[]): net.Socket {
    const to = destination(args);
    const host = to && named(to.host ?? "localhost");
    if (!to || !host || !isPort(to.port)) return connect.apply(this, args);
    const port = Number(to.port);
    if (isHere(host)) {
      // Not before it connects, as that puts a socket's own `write` back.
      connect.apply(this, args);
      if (port !== outside.proxy.port) watchProxy(this, blocked);
      return this;
    }
    const listener = (Array.isArray(args[0]) ? args[0] : args).findLast((arg) => typeof arg === "function") as Listener | undefined;
    if (isUndicis(to)) return throughTunnel(this, outside, { host, port }, connect, listener);
    blocked(host, port);
    const error = refusal(host, port, "a test reaches other machines only by HTTP, which its world answers");
    // As one whose name nobody knows, so that Node.js itself fails it.
    const lookup = (_host: string, _options: unknown, done: (error: Error) => void) => later(() => done(error));
    return connect.call(this, { ...to, host: "refused.invalid", port, lookup }, listener);
  } as typeof net.Socket.prototype.connect;
}

const refusal = (host: string, port: number, why: string) =>
  Object.assign(new Error(`Spul refused a connection to ${host}:${port}: ${why}`), { code: "ECONNREFUSED", syscall: "connect", address: host, port });

/** The first line of what is asked of a proxy: a tunnel to a host, or a whole URL. */
const TO_PROXY = /^(?:CONNECT ([^\s/]+)|[A-Z]+ (https?:\/\/[^\s/?#]+)\S*) HTTP\/1\.[01]\r\n/;

/** The other machine that `chunk` asks a proxy for, if it does. */
function askedOfProxy(chunk: unknown): { host: string; port: number } | undefined {
  if (typeof chunk !== "string" && !(chunk instanceof Uint8Array)) return undefined;
  const text = typeof chunk === "string" ? chunk : Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength).toString("latin1", 0, 8192);
  const [, tunnel, url] = TO_PROXY.exec(text) ?? [];
  const at = tunnel ? `http://${tunnel}` : url;
  if (!at || !URL.canParse(at)) return undefined;
  const { protocol, hostname, port } = new URL(at);
  const host = named(hostname.replace(/^\[|\]$/g, ""));
  return isHere(host) ? undefined : { host, port: Number(port || (protocol === "https:" ? 443 : 80)) };
}

/**
 * Refuses what `socket`, which connects to this machine, asks for when that
 * is another machine: something here is then a proxy that is not Spul's, as
 * a machine's own is, and would pass the request on unseen. Clients such as
 * the `global-agent` package have variables of their own that name one.
 */
function watchProxy(socket: net.Socket, blocked: Blocked): void {
  const { write, end } = socket as unknown as Record<"write" | "end", (...args: unknown[]) => unknown>;
  let first = true;
  /** Whether `args`, as `write` takes them, are refused. A body may say anything, so only what starts a request is read. */
  const refuses = (socket: net.Socket, args: unknown[]): boolean => {
    // On a connection that was kept: what an `http` client sends for a whole URL, and the encoding undici gives a request's head.
    const asking = (socket as unknown as { _httpMessage?: { path?: unknown } })._httpMessage?.path;
    const starts = first || args[1] === "latin1" || (typeof asking === "string" && /^https?:/i.test(asking));
    first = false;
    const to = starts ? askedOfProxy(args[0]) : undefined;
    if (!to) return false;
    blocked(to.host, to.port);
    const error = refusal(to.host, to.port, "it was asked of a proxy on this machine that is not Spul's");
    socket.destroy(error);
    const done = args.find((arg) => typeof arg === "function") as ((error: Error) => void) | undefined;
    if (done) later(() => done(error));
    return true;
  };
  socket.write = function (this: net.Socket, ...args: unknown[]) {
    return !refuses(this, args) && write.apply(this, args);
  } as typeof socket.write;
  socket.end = function (this: net.Socket, ...args: unknown[]) {
    return refuses(this, args) ? this : end.apply(this, args);
  } as typeof socket.end;
}

const isPort = (port: unknown) => port !== "" && Number.isInteger(Number(port)) && Number(port) >= 0 && Number(port) < 65536;

/** Makes a TLS connection in a tunnel do what one of its own does. */
function as(secured: tls.TLSSocket, tunnel: Tunnel, timeout: number | undefined): tls.TLSSocket {
  if (timeout) secured.setTimeout(timeout);
  const { ref, unref } = secured;
  secured.ref = function () {
    tunnel.hold(true);
    return ref.call(this);
  };
  secured.unref = function () {
    tunnel.hold(false);
    return unref.call(this);
  };
  return secured;
}

/** Connects `socket` to a host in a tunnel, and lets it say that it is connected once that is open. */
function throughTunnel(
  socket: net.Socket,
  outside: Outside,
  to: { host: string; port: number },
  connect: (...args: unknown[]) => net.Socket,
  listener: Listener | undefined,
): net.Socket {
  if (listener) socket.once("connect", listener);
  const own = socket.emit as (...args: unknown[]) => boolean;
  socket.emit = function (event: string | symbol, ...args: unknown[]) {
    if (event === "ready") return true;
    if (event !== "connect") return own.call(this, event, ...args);
    askTunnel(socket, to.host, to.port, (error) => {
      socket.emit = own as typeof socket.emit;
      if (error) return void socket.destroy(error);
      socket.emit("connect");
      socket.emit("ready");
    });
    return true;
  };
  return connect.call(socket, outside.proxy);
}

/** What the probe reads in a worker thread, to do there what it does here. */
const FOR_WORKERS = /^(SPUL_|(HTTPS?|NO)_PROXY$|NODE_(USE_ENV_PROXY|EXTRA_CA_CERTS|OPTIONS)$)/i;

/**
 * Node.js loads the probe into a worker thread that runs a file, but not
 * into one that runs text it is given. That one is told to load what
 * covers it, which it can from Node.js 22.12, where `require` takes a module.
 */
function installWorkers(): void {
  const file = fileURLToPath(new URL("./worker.js", import.meta.url));
  const loads = (process.features as { require_module?: boolean }).require_module;
  type Args = [filename: string | URL, options?: WorkerOptions];
  workerThreads.Worker = new Proxy(workerThreads.Worker, {
    construct(Worker, [filename, given]: Args, target) {
      const options: WorkerOptions = { ...given };
      if (options.env && options.env !== SHARE_ENV) {
        const ours = Object.entries(process.env).filter(([name]) => FOR_WORKERS.test(name));
        options.env = { ...Object.fromEntries(ours), ...options.env };
      }
      if (!options.eval || !loads) return Reflect.construct(Worker, [filename, options], target);
      const start = (flags: string[]) => Reflect.construct(Worker, [filename, { ...options, execArgv: [...flags, "--require", file] }], target);
      if (options.execArgv) return start(options.execArgv);
      try {
        return start(process.execArgv);
      } catch (e) {
        // Flags of the whole process, which a thread has without being told.
        const { code, message } = e as NodeJS.ErrnoException;
        if (code !== "ERR_WORKER_INVALID_EXEC_ARGV") throw e;
        return start(process.execArgv.filter((flag) => !message.includes(flag)));
      }
    },
  });
}

interface Destination {
  host?: string | undefined;
  port?: unknown;
}

/** Whether it is as undici, and so `fetch`, asks for a connection without TLS. Nothing there says HTTP. A client that only looks like it is refused by the proxy, which cannot read it. */
function isUndicis(to: Destination): boolean {
  return (to as net.TcpNetConnectOpts & { highWaterMark?: number }).highWaterMark === 64 * 1024 && "localAddress" in to;
}

/** Where a socket is told to connect, or `undefined` for a path on this machine. */
function destination(args: unknown[]): Destination | undefined {
  // `net.connect` has read them already, into a list with the options first.
  const first = Array.isArray(args[0]) ? args[0][0] : args[0];
  if (first !== null && typeof first === "object") {
    const { path, port } = first as { path?: string | null; port?: unknown };
    return path || port === undefined ? undefined : (first as Destination);
  }
  // A path is the only text that is not a number.
  if (!isPort(first)) return undefined;
  return { host: typeof args[1] === "string" && args[1] ? args[1] : undefined, port: first };
}

const CHANNEL = "spul: refused connections";

/** In a worker thread, which has no connection to Spul: the main thread's probe tells it. */
export function tellMain(): Blocked {
  const channel = new BroadcastChannel(CHANNEL);
  (channel as unknown as { unref(): void }).unref();
  return (host, port) => channel.postMessage({ host, port });
}

/** Passes on to `blocked` what the worker threads refused. */
export function hearWorkers(blocked: Blocked): void {
  const channel = new BroadcastChannel(CHANNEL);
  channel.onmessage = (event) => {
    const { host, port } = (event as unknown as { data: { host: string; port: number } }).data;
    blocked(host, port);
  };
  (channel as unknown as { unref(): void }).unref();
}
