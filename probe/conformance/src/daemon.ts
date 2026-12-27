// A fake daemon for the service probe contract (spec/probe.md, "Service
// probes"): a WebSocket server the probe under test connects to. It checks
// every message against spec/protocol.schema.json, keeps them in order,
// and lets a test wait for the one it expects and send commands.

import { readFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { Ajv2020 } from "ajv/dist/2020.js";
import addFormatsModule from "ajv-formats";
import { WebSocketServer, type WebSocket } from "ws";

const spec = fileURLToPath(new URL("../../../spec/", import.meta.url));
const read = (name: string) => JSON.parse(readFileSync(join(spec, name), "utf8")) as object;
const addFormats = addFormatsModule as unknown as (ajv: Ajv2020) => void;
const ajv = new Ajv2020({ strict: false, allErrors: true });
addFormats(ajv);
for (const name of ["protocol.schema.json", "timeline.schema.json", "world.schema.json", "services.schema.json"]) {
  ajv.addSchema(read(name));
}
const validMessage = ajv.getSchema("https://spul.dev/spec/protocol.schema.json#/$defs/ServiceProbeMessage")!;
const validCommand = ajv.getSchema("https://spul.dev/spec/protocol.schema.json#/$defs/ServiceProbeCommand")!;

/** A message from the probe, loosely typed: the schema has checked it. */
export interface Message {
  type: string;
  [key: string]: unknown;
}

export interface WorkMessage extends Message {
  type: "work";
  items: Array<{ kind: string; id: string; detail?: string; periodic?: boolean; queued?: boolean; trace_id?: string }>;
  next_due_ms: number | null;
}

export interface RecordMessage extends Message {
  type: "record";
  origin: { process: string; trace_id?: string; span_id?: string; parent_span_id?: string };
  body: { kind: string; [key: string]: unknown };
}

export interface Welcome {
  session?: string;
  clock?: "virtual" | "real";
  now_ms?: number;
  seed?: number;
  periodic?: Array<{ name: string; every_ms: number }>;
}

/** One probe's connection. */
export class Connection {
  readonly messages: Message[] = [];
  /** Messages that broke the contract, with the schema's errors. */
  readonly invalid: string[] = [];
  closed = false;
  #ws: WebSocket;
  #waiters: Array<() => void> = [];
  #nextId = 1;

  constructor(ws: WebSocket) {
    this.#ws = ws;
    ws.on("message", (data, isBinary) => {
      const text = data.toString();
      if (isBinary) this.invalid.push(`a binary frame: ${text.slice(0, 100)}`);
      let message: Message;
      try {
        message = JSON.parse(text) as Message;
      } catch {
        this.invalid.push(`not JSON: ${text.slice(0, 200)}`);
        return;
      }
      if (!validMessage(message)) {
        this.invalid.push(`${text.slice(0, 300)}: ${ajv.errorsText(validMessage.errors)}`);
      }
      this.messages.push(message);
      this.#wake();
    });
    ws.on("close", () => {
      this.closed = true;
      this.#wake();
    });
  }

  #wake(): void {
    const waiters = this.#waiters;
    this.#waiters = [];
    for (const w of waiters) w();
  }

  /**
   * The first message at or after `from` that `match` accepts, waiting for
   * it to arrive. Rejects when the connection closes first.
   */
  waitFor<T extends Message = Message>(match: (m: Message) => boolean, what: string, from = 0): Promise<T> {
    return new Promise((resolve, reject) => {
      const check = () => {
        const found = this.messages.slice(from).find(match);
        if (found) resolve(found as T);
        else if (this.closed) reject(new Error(`the probe closed its connection before ${what}`));
        else this.#waiters.push(check);
      };
      check();
    });
  }

  /** The first `work` message at or after `from` that `match` accepts. */
  waitForWork(match: (w: WorkMessage) => boolean, what: string, from = 0): Promise<WorkMessage> {
    return this.waitFor<WorkMessage>((m) => m.type === "work" && match(m as WorkMessage), what, from);
  }

  /** The latest `work` message. */
  lastWork(): WorkMessage | undefined {
    return this.messages.filter((m): m is WorkMessage => m.type === "work").at(-1);
  }

  /** The `record` messages so far. */
  records(): RecordMessage[] {
    return this.messages.filter((m): m is RecordMessage => m.type === "record");
  }

  /** Sends a command the schema accepts. */
  send(command: Record<string, unknown>): void {
    if (!validCommand(command)) throw new Error(`the test sent a bad command: ${ajv.errorsText(validCommand.errors)}`);
    this.#ws.send(JSON.stringify(command));
  }

  /** Answers `hello` with `welcome`. */
  welcome(w: Welcome = {}): void {
    this.send({
      type: "welcome",
      session: w.session ?? "s1",
      clock: w.clock ?? "virtual",
      now_ms: w.now_ms ?? 946684800000,
      seed: w.seed ?? 0,
      periodic: w.periodic ?? [],
    });
  }

  /** Sends a command with a fresh id and waits for its reply. */
  async command(command: Record<string, unknown>): Promise<Message> {
    const id = this.#nextId++;
    const from = this.messages.length;
    this.send({ ...command, id });
    return this.waitFor((m) => m.type === "reply" && m.id === id, `the reply to ${String(command.type)} ${id}`, from);
  }

  /** Closes the connection, as the daemon does to refuse a probe. */
  close(reason = "refused"): void {
    this.#ws.close(4000, reason);
  }
}

export class FakeDaemon {
  readonly url: string;
  readonly connections: Connection[] = [];
  #server: Server;
  #wss: WebSocketServer;
  #waiters: Array<() => void> = [];

  private constructor(server: Server, wss: WebSocketServer, url: string) {
    this.#server = server;
    this.#wss = wss;
    this.url = url;
    wss.on("connection", (ws) => {
      this.connections.push(new Connection(ws));
      const waiters = this.#waiters;
      this.#waiters = [];
      for (const w of waiters) w();
    });
  }

  static async start(): Promise<FakeDaemon> {
    const server = createServer((_req, res) => {
      res.statusCode = 404;
      res.end();
    });
    const wss = new WebSocketServer({ server, path: "/probe" });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const address = server.address();
    if (!address || typeof address === "string") throw new Error("no address");
    return new FakeDaemon(server, wss, `ws://127.0.0.1:${address.port}/probe`);
  }

  /** The `n`th connection (from 0), waiting for it. */
  connection(n = 0): Promise<Connection> {
    return new Promise((resolve) => {
      const check = () => {
        const c = this.connections[n];
        if (c) resolve(c);
        else this.#waiters.push(check);
      };
      check();
    });
  }

  async stop(): Promise<void> {
    for (const ws of this.#wss.clients) ws.terminate();
    await new Promise<void>((resolve) => this.#wss.close(() => resolve()));
    await new Promise<void>((resolve) => this.#server.close(() => resolve()));
  }
}
