// The world a test runs in: the [world] table of spul.toml and the tape
// file format, mirroring spec/world.schema.json. See spec/world.md.

/** A request's method (any case) and a URL glob, where * matches any run of characters. */
export interface RequestMatch {
  method?: string;
  url: string;
}

/** At most one of body, json and file. file is relative to the directory of spul.toml. */
export type FixtureResponse = { headers?: Record<string, string> } & (
  | ({ status?: number; dir?: never; base?: never; fallback?: never; except?: never } & (
      | { body?: string; json?: never; file?: never }
      | { json: unknown; body?: never; file?: never }
      | { file: string; body?: never; json?: never }
    ))
  | {
      /** A directory a bundler wrote, served as a static host serves it. */
      dir: string;
      /** The path dir is served under; "/" when absent. */
      base?: string;
      /** The file in dir that answers a page load of a path that names no file. */
      fallback?: string;
      /** Paths that never get the fallback, where * matches any run of characters. */
      except?: string[];
      status?: never;
      body?: never;
      json?: never;
      file?: never;
    }
);

export interface Fixture {
  match: RequestMatch;
  response: FixtureResponse;
}

export interface TapesDecl {
  /** Defaults to "tapes". */
  dir?: string;
  /** The slice whose services answer while a tape is recorded. Defaults to
   * the world's `slice`. */
  slice?: string;
  /** What a replayed request that differs from the taped one does: the run
   * says so ("report", the default) or the test fails. */
  requests?: "report" | "fail";
  /** Body fields that are not compared with the tape's. */
  varies?: string[];
}

/** The default of ClockDecl.soon_ms. */
export const SOON_MS = 300;

export interface ClockDecl {
  /** "virtual" by default. */
  mode?: "virtual" | "real";
  /** RFC 3339; defaults to 2000-01-01T00:00:00Z. */
  start?: string;
  /** How soon a timer the page sets must fall due for an action to run it before it settles; 300 by default. */
  soon_ms?: number;
}

export interface Viewport {
  width: number;
  height: number;
  device_pixel_ratio?: number;
}

export interface Device {
  locale?: string;
  timezone?: string;
  viewport?: Viewport;
  color_scheme?: "light" | "dark";
  /** Whether the person prefers less motion. */
  reduced_motion?: boolean;
  /** What the browser says it is. */
  user_agent?: string;
  /** A touch screen: a tap is a finger's. */
  touch?: boolean;
  location?: Location;
  /** What the person answers when the app asks, by the permission's name. */
  permissions?: Record<string, "granted" | "denied">;
}

/** Where the device is, in degrees. accuracy is in metres, 1 when absent. */
export interface Location {
  latitude: number;
  longitude: number;
  accuracy?: number;
}

export interface SnapshotDecl {
  /** A module path relative to spul.toml, optionally #export. */
  setup: string;
  /** Keys of [databases] the snapshot captures with the browser state. */
  databases?: string[];
}

/** Which calls a fault touches; from narrows it to calls made by browser or one service. */
export interface FaultMatch {
  method?: string;
  url: string;
  from?: string;
}

interface AnswerFault {
  kind: "answer";
  match: FaultMatch;
  status: number;
  headers?: Record<string, string>;
  times?: number;
}

interface FaultTiming {
  /**
   * Whether it also meets the calls that services make while the slice
   * starts. Without it, a fault begins once the slice is ready.
   */
  from_start?: boolean;
}

/** One declared fault. See spec/world.md. */
export type Fault = FaultTiming &
  (
    | { kind: "latency"; match: FaultMatch; ms: number }
    | { kind: "drop"; match: FaultMatch; times?: number }
    | { kind: "reorder"; match: FaultMatch; window: number }
    | { kind: "partition"; between: [string, string] }
    | (AnswerFault & ({ body?: string; json?: never } | { json: unknown; body?: never }))
  );

/**
 * Values replaced with REDACTED at capture: header values and URL query
 * parameters by name, and JSON and form body fields (a name anywhere, or a
 * dotted path from the root). fill maps a redacted request header to the
 * environment variable contract.check sends in its place. See spec/world.md.
 */
export interface Redact {
  headers?: string[];
  query?: string[];
  fill?: Record<string, string>;
  fields?: string[];
}

/** What a redacted header value or field holds. */
export const REDACTED = "spul:redacted";

/** The fields a per-test override may change. */
export interface WorldSettings {
  fixtures?: Record<string, Fixture>;
  tapes?: TapesDecl;
  /** Host patterns, such as localhost:* or *.example.com. */
  pass_through?: string[];
  polls?: RequestMatch[];
  clock?: ClockDecl;
  seed?: number;
  device?: Device;
  /** Headers the app's servers get with each request of the browser, by name. */
  headers?: Record<string, string>;
  /** Cookies the browser has as the app opens, by name. */
  cookies?: Record<string, string>;
  /** The snapshot each test starts from: a key of World.snapshots. */
  snapshot?: string;
  /** The slice whose services run for real: a key of [slices]. */
  slice?: string;
  /** Faults the world injects, in order. An override replaces the list. */
  faults?: Fault[];
}

/** Changes for the tests whose names match the glob in tests. */
export interface WorldOverride extends WorldSettings {
  tests: string;
}

/** The [world] table of spul.toml. Every field is optional. */
export interface World extends WorldSettings {
  /** "gated" by default. */
  network?: "gated" | "open";
  snapshots?: Record<string, SnapshotDecl>;
  /** Holds for the whole repository. */
  redact?: Redact;
  /** Applied in order; a later override wins field by field, fixtures merge by name. */
  overrides?: WorldOverride[];
}

export type BodyEncoding = "utf8" | "base64";

/** By lower-case name; a header sent more than once (set-cookie) keeps each value in a list. */
export type TapeHeaders = Record<string, string | string[]>;

export interface TapeEntry {
  /** For an entry a service answered: where it came from. */
  provenance?: TapeProvenance;
  request: { method: string; url: string; headers?: TapeHeaders; body?: string; encoding?: BodyEncoding };
  response: { status: number; headers?: TapeHeaders; body?: string; encoding?: BodyEncoding };
}

/** One test's recorded traffic, in <package>/tapes/<suite>/<test>.json. */
export interface Tape {
  version: 1;
  test: string;
  recorded_at: string;
  entries: TapeEntry[];
}

/** The service that answered a tape entry, the dependency hash of its slice's code when recorded, and whether a person accepted it. */
export type TapeProvenance = { service: string; code: string } & (
  | { status: "provisional"; accepted_by?: never }
  | { status: "accepted"; accepted_by: string }
);

/** The wall time a virtual clock starts at when [world] gives none. */
export const DEFAULT_CLOCK_START = "2000-01-01T00:00:00Z";

/**
 * A snapshot's inputs: the setup function's dependency hash folded with the
 * test's device, clock and seed. The same as Rust's snapshot_inputs; see
 * spec/world.md.
 */
export async function snapshotInputs(
  setupHash: string,
  world: { device?: Device; clock?: ClockDecl; seed?: number; headers?: Record<string, string>; cookies?: Record<string, string> },
): Promise<string> {
  const device = world.device ?? {};
  const v = device.viewport;
  const viewport = v ? `${v.width}x${v.height}${v.device_pixel_ratio === undefined ? "" : `@${v.device_pixel_ratio}`}` : "";
  const text = [
    "spul.snapshot-inputs.v1",
    `setup=${setupHash}`,
    `locale=${device.locale ?? ""}`,
    `timezone=${device.timezone ?? ""}`,
    `viewport=${viewport}`,
    // Only where given, so that the snapshots of before keep their ids.
    ...(["color_scheme", "reduced_motion", "user_agent", "touch"] as const).flatMap((field) =>
      device[field] === undefined ? [] : [`${field}=${device[field]}`],
    ),
    ...(device.location ? [`location=${device.location.latitude},${device.location.longitude},${device.location.accuracy ?? 1}`] : []),
    ...Object.entries(device.permissions ?? {})
      .sort(([a], [b]) => (a < b ? -1 : 1))
      .map(([name, answer]) => `permission=${name}:${answer}`),
    ...Object.entries(world.headers ?? {})
      .map(([name, value]) => [name.toLowerCase(), value] as const)
      .sort(([a], [b]) => (a < b ? -1 : 1))
      .map(([name, value]) => `header=${name}:${value}`),
    ...Object.entries(world.cookies ?? {})
      .sort(([a], [b]) => (a < b ? -1 : 1))
      .map(([name, value]) => `cookie=${name}=${value}`),
    `clock=${world.clock?.mode ?? "virtual"}@${world.clock?.start ?? DEFAULT_CLOCK_START}+${world.clock?.soon_ms ?? SOON_MS}`,
    `seed=${world.seed ?? 0}`,
  ].join("\n");
  return sha256(text);
}

async function sha256(text: string): Promise<string> {
  const digest = await globalThis.crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return `sha256:${Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("")}`;
}

/** A database's inputs: its migrations' and seed's dependency hashes. The same as Rust's database_inputs; see spec/world.md. */
export function databaseInputs(migrationsHash: string, seedHash?: string): Promise<string> {
  return sha256(["spul.database-inputs.v1", `migrations=${migrationsHash}`, `seed=${seedHash ?? ""}`].join("\n"));
}

/** The inputs of a Redis database, which starts empty. The same as Rust's redis_inputs; see spec/world.md. */
export function redisInputs(): Promise<string> {
  return sha256("spul.database-inputs.v1\nengine=redis");
}

/** The inputs of a database of an engine other than Postgres and Redis. The same as Rust's engine_inputs; see spec/world.md. */
export function engineInputs(engine: "mongodb" | "mysql" | "mariadb" | "sqlite", migrationsHash?: string, seedHash?: string): Promise<string> {
  return sha256(["spul.database-inputs.v1", `engine=${engine}`, `migrations=${migrationsHash ?? ""}`, `seed=${seedHash ?? ""}`].join("\n"));
}

/** A snapshot's inputs with its databases' inputs folded in, by name. The same as Rust's fold_databases. */
export function foldDatabases(inputs: string, databases: Record<string, string>): Promise<string> {
  const lines = Object.keys(databases)
    .sort()
    .map((name) => `${name}=${databases[name]}`);
  return sha256(["spul.snapshot-databases.v1", `inputs=${inputs}`, ...lines].join("\n"));
}
