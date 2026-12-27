import { drizzle } from "drizzle-orm/node-postgres";
import { Pool } from "pg";

import * as schema from "./schema";

function connect() {
  const pool = new Pool({ connectionString: process.env.DATABASE_URL });
  // An idle connection that drops is replaced by the next query.
  pool.on("error", (error) => console.error("postgres:", error.message));
  return drizzle(pool, { schema, casing: "snake_case" });
}

// `next dev` loads this module again on each edit; keep the one pool.
const shared = globalThis as { shopDb?: ReturnType<typeof connect> };

export const db = shared.shopDb ?? connect();
if (process.env.NODE_ENV !== "production") shared.shopDb = db;

export type Transaction = Parameters<Parameters<typeof db.transaction>[0]>[0];
