// The commands a service sends to MongoDB through its driver, `mongodb`, which
// Mongoose uses too: each one that MongoDB answers is recorded, with the
// collection and the fields that its filter names but never a value, and how
// many documents it was about. Each is work until it is answered, and so is
// waiting for a connection, but not a read that waits for something to come.
//
// The driver tells of its commands itself (`monitorCommands`), in the context
// of whoever asked for them.

import { AsyncResource, type AsyncLocalStorage } from "node:async_hooks";
import type { Trace } from "./http.ts";
import type { QueryBody } from "./pg.ts";
import type { Work } from "./work.ts";

/** What the instrumentation needs from the rest of the probe. */
export interface MongoProbe {
  work: Work;
  trace: AsyncLocalStorage<Trace | undefined>;
  record(body: QueryBody, trace: Trace | undefined): void;
  now(): number;
  own: { setImmediate: typeof setImmediate };
  /** A random id that owes nothing to the session's seed. */
  uuid(): string;
}

type Doc = Record<string, unknown>;

interface Started {
  address: string;
  requestId: number;
  commandName: string;
  command: Doc;
}

interface Ended {
  requestId: number;
  /** Of one that succeeded. */
  reply?: unknown;
}

interface Client {
  monitorCommands: boolean;
  on(event: string, listener: (event: never) => void): unknown;
}

/** What the driver asks for itself, and what shows a server is there. */
const HOUSEKEEPING = new Set("hello isMaster ismaster saslStart saslContinue authenticate getnonce logout ping endSessions killCursors".split(" "));

const isDoc = (it: unknown): it is object => typeof it === "object" && it !== null && !Array.isArray(it);
/** The fields of a document, which the driver takes as a `Map` too. */
const entriesOf = (doc: unknown): Array<[string, unknown]> => (doc instanceof Map ? [...doc] : isDoc(doc) ? Object.entries(doc) : []);
const listOf = (it: unknown): unknown[] => (Array.isArray(it) ? it : []);

/** The fields that a filter names, in its order. One that it looks into with `$elemMatch` goes by what it looks at there. */
function* fieldsOf(filter: unknown, path = ""): Generator<string> {
  for (const [key, value] of entriesOf(filter)) {
    if (key === "$and" || key === "$or" || key === "$nor") for (const one of listOf(value)) yield* fieldsOf(one, path);
    if (key.startsWith("$")) continue;
    const field = path + key;
    const inside = [...insideOf(value, `${field}.`)];
    if (inside.length) yield* inside;
    else yield field;
  }
}

/** The fields that the `$elemMatch`es of a field's condition name. */
function* insideOf(condition: unknown, path: string): Generator<string> {
  for (const [key, value] of entriesOf(condition)) {
    if (key === "$elemMatch") yield* fieldsOf(value, path);
    if (key === "$not") yield* insideOf(value, path);
    if (key === "$all") for (const one of listOf(value)) yield* insideOf(one, path);
  }
}

const braces = (filters: unknown[]): string => {
  const fields = new Set(filters.flatMap((it) => [...fieldsOf(it)]));
  return fields.size ? ` {${[...fields].join(", ")}}` : "";
};

function stageOf(stage: unknown): string {
  const [name, value] = entriesOf(stage)[0] ?? ["", undefined];
  return name === "$match" ? name + braces([value]) : name;
}

/** How a command goes, with no value in it. */
export function statementOf(name: string, command: Doc): string {
  if (name === "bulkWrite") {
    const names = listOf(command["nsInfo"]).map((it) => String((it as Doc)["ns"]).replace(/^[^.]*\./, ""));
    return names.length ? `${name} ${[...new Set(names)].join(", ")}` : name;
  }
  const collection = name === "getMore" ? command["collection"] : command[name];
  const words = typeof collection === "string" ? `${name} ${collection}` : name;
  if (name === "aggregate") return `${words} [${listOf(command["pipeline"]).map(stageOf).join(", ")}]`;
  const several = [...listOf(command["updates"]), ...listOf(command["deletes"])].map((it) => (it as Doc)["q"]);
  return words + braces([command["filter"], command["query"], ...several]);
}

const count = (it: unknown): number => Math.max(0, Number(it ?? 0)) || 0;

/** How many documents, or values, an answer is about. */
export function rowsOf(name: string, reply: Doc): number {
  if (name === "count") return 1;
  if (name === "distinct") return listOf(reply["values"]).length;
  if (name === "findAndModify") return Math.min(1, count((reply["lastErrorObject"] as Doc | undefined)?.["n"] ?? (reply["value"] ? 1 : 0)));
  // Its cursor holds what went wrong.
  if (name === "bulkWrite") return ["nInserted", "nMatched", "nDeleted", "nUpserted"].reduce((n, it) => n + count(reply[it]), 0);
  const cursor = reply["cursor"] as Doc | undefined;
  if (cursor) return listOf(cursor["firstBatch"] ?? cursor["nextBatch"]).length;
  return count(reply["n"]);
}

const failed = (reply: Doc): boolean => listOf(reply["writeErrors"]).length > 0 || count(reply["nErrors"]) > 0;

/** Whether a command opens a cursor whose later batches wait for something new. */
const waits = (command: Doc): boolean => command["tailable"] === true || entriesOf(listOf(command["pipeline"])[0])[0]?.[0] === "$changeStream";

/**
 * Adds work. It ends a little after what it returns is called: what the driver
 * does next for the same caller, or the caller with the answer, comes only
 * some promises later.
 */
function busy(probe: MongoProbe, id: string): () => void {
  const trace = probe.trace.getStore();
  const end = probe.work.add({ kind: "message", id: `MongoDB: ${id}`, ...(trace && { trace_id: trace.trace_id }) });
  return () => void probe.own.setImmediate(end);
}

/** Follows what a client does from now on. */
function follow(client: Client, probe: MongoProbe): void {
  /** Those who wait for a connection to each server, who get one in the order they came. */
  const waiting = new Map<string, Array<() => void>>();
  client.on("connectionCheckOutStarted", ({ address }: { address: string }) => {
    const line = waiting.get(address) ?? [];
    waiting.set(address, line);
    line.push(busy(probe, "a connection"));
  });
  const got = ({ address }: { address: string }) => waiting.get(address)?.shift()?.();
  client.on("connectionCheckedOut", got);
  client.on("connectionCheckOutFailed", got);

  const under = new Map<number, { end: () => void; done(reply: Doc): void }>();
  /** The cursors, by server, whose next batch waits for something new. */
  const tails = new Set<string>();
  client.on("commandStarted", ({ address, requestId, commandName: name, command }: Started) => {
    if (HOUSEKEEPING.has(name)) {
      if (name === "killCursors") for (const id of listOf(command["cursors"])) tails.delete(`${address} ${String(id)}`);
      return;
    }
    const trace = probe.trace.getStore();
    const started = probe.now();
    const statement = statementOf(name, command);
    const tail = name === "getMore" && tails.has(`${address} ${String(command["getMore"])}`);
    under.set(requestId, {
      end: tail ? () => {} : busy(probe, statement),
      done(reply) {
        const cursor = String((reply["cursor"] as Doc | undefined)?.["id"] ?? 0);
        if (waits(command) && cursor !== "0") tails.add(`${address} ${cursor}`);
        if (tail && cursor === "0") tails.delete(`${address} ${String(command["getMore"])}`);
        const rows = rowsOf(name, reply);
        if (rows === 0 && (tail || failed(reply))) return;
        probe.record({ kind: "query", database: address, statement, rows, duration_ms: Math.max(0, probe.now() - started) }, trace);
      },
    });
  });
  const ended = ({ requestId, reply }: Ended) => {
    const its = under.get(requestId);
    if (!its) return;
    under.delete(requestId);
    its.end();
    try {
      if (isDoc(reply)) its.done(reply as Doc);
    } catch {
      // Recording never breaks the service.
    }
  };
  client.on("commandSucceeded", ended);
  client.on("commandFailed", ended);
}

/** The files of the driver that are changed, besides its client. */
export interface MongoFiles {
  utils: { uuidV4?: () => Buffer };
  pool: { ConnectionPool: { prototype: object } };
}

/**
 * Has whoever waits for a connection go on where they asked for it, and not
 * where another gave one back. From version 6 on a promise does that.
 */
function instrumentPool({ ConnectionPool }: MongoFiles["pool"]): void {
  const pool = ConnectionPool.prototype as { checkOut: (...args: unknown[]) => unknown };
  const checkOut = pool.checkOut;
  pool.checkOut = function (...args) {
    return checkOut.apply(this, args.map((it) => (typeof it === "function" ? AsyncResource.bind(it as () => void) : it)));
  };
}

/**
 * Follows each client of the driver from when it connects, which is before its
 * first command.
 */
export function instrumentMongodb({ MongoClient }: { MongoClient: { prototype: object } }, { utils, pool }: MongoFiles, probe: MongoProbe): void {
  // MongoDB knows the sessions of its clients by these, and refuses a write
  // from one that seems to go back. So they are no part of the seeded numbers,
  // which another process of the service, or a later run of it, has too.
  if (!utils.uuidV4) throw new Error("this version makes the ids of its sessions another way");
  utils.uuidV4 = () => Buffer.from(probe.uuid().replaceAll("-", ""), "hex");
  const proto = MongoClient.prototype as { connect?: (this: Client, ...args: unknown[]) => unknown };
  const connect = proto.connect;
  if (!connect || !("monitorCommands" in proto)) throw new Error("this version does not tell of its commands");
  instrumentPool(pool);
  const met = new WeakSet<Client>();
  proto.connect = function (...args) {
    if (!met.has(this)) {
      met.add(this);
      this.monitorCommands = true;
      follow(this, probe);
    }
    const over = busy(probe, "connect");
    let connected: unknown;
    try {
      connected = connect.apply(this, args);
    } catch (e) {
      over();
      throw e;
    }
    // Before version 5, one that is given a callback returns nothing.
    if (typeof (connected as Promise<unknown> | undefined)?.then === "function") (connected as Promise<unknown>).then(over, over);
    else over();
    return connected;
  };
}
