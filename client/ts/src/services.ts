// The services behind a client: the [services], [slices] and [databases]
// tables of spul.toml, mirroring spec/services.schema.json. See
// spec/services.md.

/** Work a service does on a schedule. Settling never waits for it. */
export interface PeriodicWork {
  name: string;
  every_ms: number;
}

interface ServiceFields {
  /** The program and its arguments, run without a shell in dir. */
  start: string[];
  /** Relative to spul.toml; its directory when absent. */
  dir?: string;
  /** Processes of the service that run beside start, such as a job runner: each run as start is. */
  workers?: string[][];
  /** The one port it can listen on. When absent, each session gives it a free one, as PORT and wherever start, workers or env have ${port}. */
  port?: number;
  /** A path Spul polls with GET until it answers 2xx; without it, ready once the port accepts connections. */
  ready?: string;
  env?: Record<string, string>;
  /** One or more keys of ServicesConfig.databases; Spul sets each one's variable. */
  database?: string | [string, ...string[]];
  periodic?: PeriodicWork[];
}

/** One service. runtime other has no probe, so probe cannot be true there. */
export type Service = ServiceFields &
  ({ runtime: "node" | "python" | "ruby"; probe?: boolean } | { runtime: "other"; probe?: false });

/** Services that run for real in a test. Calls to any other service are answered by the world. */
export interface Slice {
  services: string[];
}

/** The command that builds a database, as the project itself runs it. */
export interface Migrate {
  /** The program and its arguments, run without a shell in dir, with DATABASE_URL, or the variable of its database, naming an empty database. */
  command: string[];
  /** Relative to spul.toml; its directory when absent. */
  dir?: string;
  env?: Record<string, string>;
  /** The files and directories that decide what it writes, relative to spul.toml. */
  inputs: string[];
}

interface DatabaseFields {
  /** The variable that carries its URL; DATABASE_URL for postgres, mysql, mariadb and sqlite, REDIS_URL for redis and MONGODB_URI for mongodb when absent. */
  variable?: string;
}

interface SqlFields extends DatabaseFields {
  /** Further databases that belong to this one: each a name, by the variable that carries its URL. */
  also?: Record<string, string>;
  /** The function that fills it after the migrations: a module path relative to spul.toml, optionally #name. */
  seed?: string;
}

interface PostgresFields extends SqlFields {
  engine: "postgres";
}

interface MysqlFields extends SqlFields {
  engine: "mysql" | "mariadb";
  /** The form of its URL; mysql://{user}@{host}:{port}/{database} when absent. */
  url?: string;
}

/** A SQLite database: a file, which each session has a copy of. With nothing to build it, there is no file until the service makes one. */
interface SqliteFields extends DatabaseFields {
  engine: "sqlite";
  /** What its variable holds, with {path} where the path of the file goes; sqlite:///{path} when absent. */
  url?: string;
  /** Further databases that belong to this one: each a name, by the variable that carries its URL. */
  also?: Record<string, string>;
}

/** A Redis database, which starts empty. */
interface RedisFields extends DatabaseFields {
  engine: "redis";
}

/** A MongoDB database, which starts empty unless the project's own command fills it. */
interface MongodbFields extends DatabaseFields {
  engine: "mongodb";
  migrate?: Migrate;
}

/**
 * A database Spul runs. A Postgres, a MySQL or a MariaDB one is built by a directory of files
 * applied in name order or by the project's own command.
 */
export type Database =
  | ((PostgresFields | MysqlFields) &
      ({ migrations: string; migrate?: never } | { migrate: Migrate; migrations?: never }))
  | (SqliteFields & ({ migrations?: string; migrate?: never } | { migrate: Migrate; migrations?: never }))
  | RedisFields
  | MongodbFields;

/** The three tables, as they sit side by side in spul.toml. */
export interface ServicesConfig {
  services?: Record<string, Service>;
  slices?: Record<string, Slice>;
  databases?: Record<string, Database>;
}

/** Whether Spul loads a probe into the service: never for runtime other, otherwise unless probe is false. */
export function hasProbe(service: Service): boolean {
  return service.runtime !== "other" && service.probe !== false;
}
