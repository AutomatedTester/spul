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

interface Connection {
  on(event: string, listener: (event: never) => void): unknown;
}

/** What the driver asks for itself, and what shows a server is there. */
const HOUSEKEEPING = new Set("hello isMaster ismaster saslStart saslContinue authenticate getnonce logout ping endSessions killCursors".split(" "));

/** The commands whose own value is the collection they are on. Another's may be anything, such as a user's name. */
const ON_A_COLLECTION = new Set(
  ("aggregate collMod collStats compact convertToCapped count create createIndexes createSearchIndexes delete distinct drop dropIndexes dropSearchIndex " +
    "find findAndModify findandmodify insert listIndexes mapReduce planCacheClear reIndex update updateSearchIndex validate").split(" "),
);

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
  const collection = name === "getMore" ? command["collection"] : ON_A_COLLECTION.has(name) && command[name];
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
  if (name === "findAndModify" || name === "findandmodify") return Math.min(1, count((reply["lastErrorObject"] as Doc | undefined)?.["n"] ?? (reply["value"] ? 1 : 0)));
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

/** What follows the commands on each connection, which is given to it once. */
function follower(probe: MongoProbe): (connection: Connection) => void {
  const met = new WeakSet<Connection>();
  /** The cursors, by server, whose next batch waits for something new. */
  const tails = new Set<string>();
  return (connection) => {
    if (met.has(connection)) return;
    met.add(connection);
    const under = new Map<number, { end: () => void; done(reply: Doc): void }>();
    connection.on("commandStarted", ({ address, requestId, commandName: name, command }: Started) => {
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
    connection.on("commandSucceeded", ended);
    connection.on("commandFailed", ended);
  };
}

type Callback = (error: unknown, result?: unknown) => unknown;

/**
 * Calls `fn`, which answers by a promise or, in the driver before version 6,
 * by the callback it was given last. `over` is called once it has, and with
 * what it gave.
 */
function until(fn: (...args: unknown[]) => unknown, self: unknown, args: unknown[], over: (result?: unknown) => void): unknown {
  const callback = args.at(-1);
  const called = typeof callback === "function";
  // It goes on where it asked, and not where another gave a connection back,
  // as a promise does.
  const back = called && AsyncResource.bind((error: unknown, result?: unknown) => (over(result), (callback as Callback)(error, result)));
  let result: unknown;
  try {
    result = fn.apply(self, back ? [...args.slice(0, -1), back] : args);
  } catch (e) {
    over();
    throw e;
  }
  if (called) return result;
  if (typeof (result as Promise<unknown> | undefined)?.then !== "function") {
    over();
    return result;
  }
  return (result as Promise<unknown>).then(
    (it) => (over(it), it),
    (e: unknown) => {
      over();
      throw e;
    },
  );
}

/** The files of the driver that are changed, besides its client. */
export interface MongoFiles {
  utils: { uuidV4?: () => Buffer };
  pool: { ConnectionPool: { prototype: object } };
}

/**
 * Follows what each client of the driver asks for, from when it connects,
 * which is before its first command.
 */
export function instrumentMongodb({ MongoClient }: { MongoClient: { prototype: object } }, { utils, pool }: MongoFiles, probe: MongoProbe): void {
  // MongoDB knows the sessions of its clients by these, and refuses a write
  // from one that seems to go back. So they are no part of the seeded numbers,
  // which another process of the service, or a later run of it, has too.
  if (!utils.uuidV4) throw new Error("this version makes the ids of its sessions another way");
  const client = MongoClient.prototype as { connect?: (...args: unknown[]) => unknown };
  const connections = pool.ConnectionPool.prototype as { checkOut?: (...args: unknown[]) => unknown };
  const { connect } = client;
  const { checkOut } = connections;
  if (!connect || !checkOut || !("monitorCommands" in client)) throw new Error("this version does not tell of its commands");
  utils.uuidV4 = () => Buffer.from(probe.uuid().replaceAll("-", ""), "hex");
  client.connect = function (this: { monitorCommands: boolean }, ...args) {
    this.monitorCommands = true;
    const end = busy(probe, "connect");
    return until(connect, this, args, () => end());
  };
  // The connections tell of their commands themselves: a client no longer
  // hears of those under way once it is closed.
  const follow = follower(probe);
  connections.checkOut = function (...args) {
    const end = busy(probe, "a connection");
    return until(checkOut, this, args, (connection) => {
      if (connection) follow(connection as Connection);
      end();
    });
  };
}

/** What a version of Mongoose has that is changed. */
export interface Mongoose {
  Connection: { prototype: object };
  connections: object[];
}

/**
 * Has Mongoose believe the driver that it is connected. From version 8 on it
 * thinks otherwise once the driver has not heard from the server for a while,
 * by the clock of the session, which goes on by a day at once.
 */
export function instrumentMongoose({ Connection, connections }: Mongoose): void {
  const heard = "_lastHeartbeatAt";
  Object.defineProperty(Connection.prototype, heard, { configurable: true, get: () => null, set: () => {} });
  // The first is there from the start.
  for (const it of connections) Reflect.deleteProperty(it, heard);
}
