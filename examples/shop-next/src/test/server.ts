// Runs the server's code on a real Postgres, in the test's own process, with
// the shop's own migrations and its job queue. What is left to stand in for is
// Next.js: the request's cookies, its cache and its router.
import { PGlite } from "@electric-sql/pglite";
import { drizzle } from "drizzle-orm/pglite";
import { migrate } from "drizzle-orm/pglite/migrator";
import { type ConstructorOptions, fromPglite, PgBoss } from "pg-boss";
import { afterAll, beforeAll, beforeEach, vi } from "vitest";

import * as schema from "@/db/schema";
import { createQueues } from "@/jobs/queue";

const test = vi.hoisted(() => ({
  db: undefined as unknown,
  boss: undefined as unknown,
  cookies: new Map<string, string>(),
  cookieOptions: new Map<string, object>(),
}));

vi.mock("@/db", () => ({
  get db() {
    return test.db;
  },
}));
vi.mock("@/jobs/sender", () => ({ getSender: async () => test.boss }));
vi.mock("next/cache", () => ({
  cacheLife: vi.fn(),
  cacheTag: vi.fn(),
  refresh: vi.fn(),
}));
vi.mock("next/headers", () => ({
  cookies: async () => ({
    get: (name: string) => {
      const value = test.cookies.get(name);
      return value === undefined ? undefined : { name, value };
    },
    set: (name: string, value: string, options: object) => {
      test.cookies.set(name, value);
      test.cookieOptions.set(name, options);
    },
    delete: (name: string) => test.cookies.delete(name),
  }),
}));
vi.mock("next/navigation", () => ({
  useRouter: () => ({ bfcacheId: "0" }),
  redirect: (to: string) => {
    throw new Error(`redirect ${to}`);
  },
  notFound: () => {
    throw new Error("not found");
  },
}));

/** The browser's cookies, for a test to read and set. */
export const cookies = test.cookies;
/** How each cookie was last set. */
export const cookieOptions = test.cookieOptions;

const postgres = new PGlite();

/** Another connection to the job queue, such as a worker's. */
export function startJobs(options: ConstructorOptions = {}) {
  return new PgBoss({
    db: fromPglite(postgres),
    backend: "pglite",
    supervise: false,
    schedule: false,
    ...options,
  }).start();
}

beforeAll(async () => {
  const db = drizzle(postgres, { schema, casing: "snake_case" });
  await migrate(db, { migrationsFolder: "drizzle" });
  test.db = db;

  const boss = await startJobs();
  await createQueues(boss);
  test.boss = boss;
});

beforeEach(async () => {
  cookies.clear();
  cookieOptions.clear();
  await postgres.exec(
    "truncate baskets, orders restart identity cascade; delete from pgboss.job",
  );
});

afterAll(async () => {
  await (test.boss as PgBoss).stop();
  await postgres.close();
});
