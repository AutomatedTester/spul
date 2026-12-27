import { type ConstructorOptions, PgBoss } from "pg-boss";

export const RECEIPTS = "receipts";

export interface ReceiptJob {
  orderNumber: number;
}

const TEN_MINUTES = 10 * 60;

/**
 * The job queue, which lives in the shop's own database. Only the worker looks
 * after it; the web server just adds jobs.
 */
export function queue(options: ConstructorOptions = {}) {
  const boss = new PgBoss({
    connectionString: process.env.DATABASE_URL,
    application_name: "shop-jobs",
    max: 2,
    migrate: false,
    supervise: false,
    schedule: false,
    ...options,
  });
  boss.on("error", (error) => console.error("jobs:", error.message));
  return boss;
}

export async function createQueues(boss: PgBoss) {
  const options = {
    retryLimit: 5,
    retryDelay: TEN_MINUTES,
    // Wakes the worker as soon as an order commits.
    notify: true,
  };
  await boss.createQueue(RECEIPTS, options);
  // createQueue leaves a queue that is already there as it was.
  await boss.updateQueue(RECEIPTS, options);
}
