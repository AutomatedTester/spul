import "server-only";

import type { PgBoss } from "pg-boss";

import { queue } from "./queue";

const shared = globalThis as { shopJobs?: Promise<PgBoss> };

/** The queue the web server adds jobs to, connected the first time it is needed. */
export function getSender() {
  shared.shopJobs ??= queue()
    .start()
    .catch((error) => {
      shared.shopJobs = undefined;
      throw error;
    });
  return shared.shopJobs;
}
