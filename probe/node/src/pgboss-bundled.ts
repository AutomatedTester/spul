// Finds pg-boss where no hook on modules sees it: the build of a Next.js or
// Nuxt server puts it inside the service's own files, its names cut short.
//
// Its classes are `EventEmitter`s, which are Node.js's own wherever pg-boss's
// code is, so each kind of emitter is looked at as the first is made. Methods
// keep their names, and `Manager` is known by them. What cannot be reached is
// done another way: the trace is put in the statement that adds a job, and
// taken from the row that a claim gives.
//
// `PgBoss` itself is found so too, wherever it is: all it does starts at its
// methods, so what is asked of a database from there on is its own asking.
//
// Everything here runs in constructors of the service's own classes too, so
// nothing may be thrown, nor anything that is the service's be changed.

import { EventEmitter } from "node:events";
import { inBackground, onRealTime } from "./clock.ts";
import { parseTraceparent, type Trace } from "./http.ts";
import { CARRIER_KEY, instrumentPgBoss, type BossProbe, type Carrier, type Database, type Manager, type PgBossClock } from "./pgboss.ts";

/** What `Manager` has, and `PgBoss` too, which besides has the schedules. */
const METHODS = ["insert", "fetch", "complete", "fail", "work", "resume", "deleteQueue"];
/** The part that sets a timer without the clock, for how busy the process is. */
const REGISTRAR = ["constructor", "getInstances", "start", "stop"].join();
/** The part that holds its connections, one of which listens for jobs. */
const DATABASE = ["executeSql", "listen", "withTransaction"];
/** What pg-boss's own clock has, and no more. */
const CLOCK = ["clearInterval", "clearTimeout", "now", "setInterval", "setTimeout"].join();

const own = (proto: object, name: string) => Object.getOwnPropertyDescriptor(proto, name);
const names = (of: object) => Object.getOwnPropertyNames(of).sort().join();
const isBoss = (proto: object) => METHODS.every((name) => typeof own(proto, name)?.value === "function");

/** Instruments each copy of pg-boss that `known`, by its `Manager`'s prototype, says has not been. */
export function findPgBoss(probe: BossProbe, known: WeakSet<object>): void {
  current = () => probe.trace.getStore();
  const emitter = EventEmitter as unknown as { init: (this: object, ...args: unknown[]) => void };
  const init = emitter.init;
  const seen = new WeakSet<object>();
  /** The prototypes of the `Manager`s found here. */
  const found = new WeakSet<object>();
  const bosses = new WeakSet<object>();
  // `PgBoss` makes its parts as it is made itself.
  let making = false;

  const look = (made: object) => {
    const proto = Object.getPrototypeOf(made) as object | null;
    if (!proto) return;
    if (found.has(proto)) setUp(made as Manager);
    if (making && !seen.has(proto) && names(proto) === REGISTRAR) startApart(proto);
    if (making && DATABASE.every((name) => own(proto, name))) {
      if (probe.clock) waitForTurn(made as Database);
      setUpDatabase(made, probe.own);
    }
    // Each kind once, and what it extends: the service can extend `PgBoss`.
    for (let at: object | null = proto; at && at !== EventEmitter.prototype && !seen.has(at); at = Object.getPrototypeOf(at) as object | null) {
      if (isBoss(at) && own(at, "schedule")) {
        bosses.add(at);
        askApart(at, probe.asking);
      } else if (isBoss(at) && !known.has(at)) {
        known.add(at);
        instrumentPgBoss({ Manager: { prototype: at }, isOwnClock: (clock) => ours.has(clock), carried, traceOf: (job) => traces.get(job), follows }, probe);
        found.add(at);
        setUp(made as Manager);
      }
      seen.add(at);
    }
    if (inherits(proto, bosses)) {
      making = true;
      queueMicrotask(() => (making = false));
    }
  };

  emitter.init = function (...args) {
    try {
      look(this);
    } catch (e) {
      process.emitWarning(`the Spul service probe could not instrument pg-boss: ${String(e)}`);
    }
    return init.apply(this, args);
  };
}

/** How far down a class that extends `PgBoss` is looked for. */
const LONGEST = 5;
function inherits(proto: object, from: WeakSet<object>): boolean {
  let at: object | null = proto;
  for (let i = 0; at && i < LONGEST; i++, at = Object.getPrototypeOf(at) as object | null) if (from.has(at)) return true;
  return false;
}

/** Whether a clock is pg-boss's own, or one just like it, that asks Node.js and nothing else. */
const isPgBossClock = (clock: PgBossClock) =>
  Object.getPrototypeOf(clock) === Object.prototype && names(clock) === CLOCK && /^\(\)\s*=>\s*Date\.now\(\)$/.test(String(clock.now));

/** The clocks that stand in for pg-boss's own. */
const ours = new WeakSet<object>();

/** Does the rest once what is being made is made. */
function soon(fn: () => void): void {
  queueMicrotask(() => {
    try {
      fn();
    } catch (e) {
      process.emitWarning(`the Spul service probe could not follow pg-boss: ${String(e)}`);
    }
  });
}

const apart = new WeakMap<object, PgBossClock>();
/** What pg-boss is to tell the time by in place of `clock`, so that its timers count as its own. */
function keptApart(clock: PgBossClock): PgBossClock {
  // Whatever else it is told the time by is the application's.
  if (ours.has(clock) || !isPgBossClock(clock)) return clock;
  let it = apart.get(clock);
  if (!it) {
    it = {
      ...clock,
      setTimeout: (fn, ms) => inBackground(() => clock.setTimeout(fn, ms)),
      setInterval: (fn, ms) => inBackground(() => clock.setInterval(fn, ms)),
    };
    apart.set(clock, it);
    ours.add(it);
  }
  return it;
}

/** Gives a manager the clock and the database that this needs. */
function setUp(manager: Manager): void {
  soon(() => {
    const { config, db } = manager;
    if (config?.clock) config.clock = keptApart(config.clock);
    if (db) manager.db = carrying(db);
  });
}

/**
 * Has pg-boss's own connections wait on real time, as a database driver does:
 * moved on by an hour, the one that listens would be given up for dead. Asked
 * whether it is alive, it has a time to answer in that no clock is asked for.
 */
function setUpDatabase(db: { clock?: PgBossClock }, real: BossProbe["own"]): void {
  soon(() => {
    const { clock } = db;
    if (!clock || !isPgBossClock(clock)) return;
    db.clock = {
      now: clock.now,
      setTimeout: (fn, ms) => real.setTimeout(() => onRealTime(fn), ms),
      clearTimeout: (handle) => real.clearTimeout(handle as NodeJS.Timeout),
      setInterval: (fn, ms) => real.setInterval(fn, ms),
      clearInterval: (handle) => real.clearInterval(handle as NodeJS.Timeout),
    };
  });
}

/** A claim of the row where the parts of pg-boss say when each last did its work, unless it is locked. */
const CLAIM = /(\.version\s+WHERE\s[^;]*?\sFOR NO KEY UPDATE) SKIP LOCKED/;

/**
 * Has each part of pg-boss wait for the others at the row where they say when
 * they last did their work, as before 12.44.0. All that are due are so at once
 * when the clock moves, and one that finds the row locked would come back a
 * second later: by a clock that stands still again. Schedules look back a
 * minute only, so their jobs would be lost.
 *
 * One that waited, and that another process was before, is told that it was
 * not due: whether it was is from before it waited, and due but not its turn
 * is how pg-boss knows a row that is locked, which it reports as an error.
 */
function waitForTurn(db: Database): void {
  const { executeSql } = db;
  db.executeSql = async function (this: Database, text, ...rest) {
    const waiting = text.replace(CLAIM, "$1");
    const result = await executeSql.call(this, waiting, ...rest);
    if (waiting !== text) for (const row of result.rows) if (row.claimed === false) row.due = false;
    return result;
  };
}

type Call = (this: unknown, ...args: unknown[]) => unknown;

/**
 * Has all that starts at a method of `PgBoss` be its own asking, also what it
 * goes on to do by itself, but not the application's functions that it calls:
 * those it is given, and those that listen for its events.
 */
function askApart(proto: object, asking: BossProbe["asking"]): void {
  const theirs = (arg: unknown): unknown =>
    typeof arg === "function" ? (...args: unknown[]) => asking.run("application", () => (arg as Call)(...args)) : arg;
  const methods = proto as Record<string, Call>;
  for (const name of Object.getOwnPropertyNames(proto)) {
    const method = own(proto, name)!.value as Call | undefined;
    if (name === "constructor" || typeof method !== "function") continue;
    methods[name] = function (...args) {
      return asking.run("pg-boss", () => method.apply(this, args.map(theirs)));
    };
  }
  const emit = methods["emit"]!;
  methods["emit"] = function (...args) {
    return asking.run("application", () => emit.apply(this, args));
  };
}

/** Has what a part sets as it starts count as pg-boss's own. */
function startApart(proto: object): void {
  const start = own(proto, "start")!.value as (...args: unknown[]) => unknown;
  (proto as { start: unknown }).start = function (this: unknown, ...args: unknown[]) {
    return inBackground(() => start.apply(this, args));
  };
}

const warned = new WeakSet<object>();
/** Whether a manager is of a version that can be followed: earlier ones have no clock. */
function follows(manager: Manager): boolean {
  if (manager.config?.clock) return true;
  const proto = Object.getPrototypeOf(manager) as object;
  if (!warned.has(proto)) process.emitWarning("the Spul service probe could not instrument pg-boss: this version is too old");
  warned.add(proto);
  return false;
}

/** The trace of each job that was claimed. */
const traces = new WeakMap<object, Trace>();
const carriers = new WeakMap<object, Database>();
const wrappers = new WeakSet<object>();

/** The arguments of a call to `Manager`, with any database in them one that carries traces. */
function carried(args: unknown[]): unknown[] {
  return args.map((arg) => {
    if (arg === null || typeof arg !== "object" || Array.isArray(arg)) return arg;
    const { db, options } = arg as { db?: Database; options?: { db?: Database } };
    if (typeof db?.executeSql === "function") return { ...arg, db: carrying(db) };
    if (typeof options?.db?.executeSql === "function") return { ...arg, options: { ...options, db: carrying(options.db) } };
    return arg;
  });
}

/**
 * `db`, but one through which the jobs added get the trace they are added in,
 * and those claimed bring theirs. It is the application's, perhaps, so it is
 * not changed.
 */
function carrying(db: Database): Database {
  if (wrappers.has(db)) return db;
  const made = carriers.get(db);
  if (made) return made;
  const executeSql: Database["executeSql"] = async (text, values, ...rest) => {
    const trace = current();
    const result = await db.executeSql(trace ? withTrace(text, trace) : text, values, ...rest);
    for (const row of Array.isArray(result?.rows) ? result.rows : []) {
      const trace = row?.__traceContext ? traceIn(row.__traceContext) : undefined;
      if (trace) traces.set(row, trace);
    }
    return result;
  };
  const withTransaction: Database["withTransaction"] = (fn, ...rest) => db.withTransaction!((tx) => fn(carrying(tx)), ...rest);
  // Its target is empty, as what a proxy says of a frozen one must be true.
  const wrapper = new Proxy({} as Database, {
    get(_target, key) {
      if (key === "executeSql") return executeSql;
      const value = Reflect.get(db, key, db) as unknown;
      if (typeof value !== "function") return value;
      if (key === "withTransaction") return withTransaction;
      return (...args: unknown[]) => (value as (...args: unknown[]) => unknown).apply(db, args);
    },
    set: (_target, key, value) => Reflect.set(db, key, value, db),
    has: (_target, key) => key in db,
  });
  carriers.set(db, wrapper);
  wrappers.add(wrapper);
  return wrapper;
}

/** The trace that what runs now is in. */
let current: () => Trace | undefined = () => undefined;

/** Where a statement that adds jobs, a flow's too, says what to keep of the context of each. */
const CONTEXT = '"__traceContext" as trace_context';

/** A statement, that keeps `trace` too with any jobs it adds. */
function withTrace(text: string, trace: Trace): string {
  // A header is checked as it is read: there is nothing in it to escape.
  const ours = `'${JSON.stringify({ [CARRIER_KEY]: trace.header })}'::jsonb`;
  return text.replaceAll(CONTEXT, `CASE WHEN jsonb_typeof("__traceContext") = 'object' THEN "__traceContext" || ${ours} ELSE ${ours} END as trace_context`);
}

function traceIn(carrier: unknown): Trace | undefined {
  try {
    // A driver may give JSON back as text.
    const it = (typeof carrier === "string" ? JSON.parse(carrier) : carrier) as Carrier;
    return parseTraceparent(it?.[CARRIER_KEY]);
  } catch {
    return undefined;
  }
}
