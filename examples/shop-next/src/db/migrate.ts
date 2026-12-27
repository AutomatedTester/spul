// Brings the database up to date: the shop's tables, then the job queue's.
// Run it before a new version starts.
import { migrate } from "drizzle-orm/node-postgres/migrator";
import { fileURLToPath } from "node:url";

import { db } from "@/db";
import { createQueues, queue } from "@/jobs/queue";

await migrate(db, {
  migrationsFolder: fileURLToPath(new URL("../../drizzle", import.meta.url)),
});

const boss = queue({ migrate: true });
await boss.start();
await createQueues(boss);
await boss.stop();

await db.$client.end();
