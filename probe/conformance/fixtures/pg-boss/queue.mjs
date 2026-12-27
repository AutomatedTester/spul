// The shop's queues, as its web server and its worker both open them.

import pg from "pg";
import { PgBoss } from "pg-boss";

export const pool = new pg.Pool({ connectionString: process.env.DATABASE_URL });

export async function openQueue() {
  // Named, as the hosting's list of connections shows them.
  const boss = new PgBoss({ connectionString: process.env.DATABASE_URL, application_name: "shop-jobs", useListenNotify: true });
  boss.on("error", (error) => console.error(error));
  await boss.start();
  await boss.createQueue("undelivered");
  await boss.createQueue("receipt", { retryLimit: 1, retryDelay: 0, deadLetter: "undelivered", notify: true });
  await boss.createQueue("reminder", { retryLimit: 1, retryDelay: 600 });
  await boss.createQueue("export", { retryLimit: 1, retryDelay: 60 });
  await boss.createQueue("invoice", { retryLimit: 0 });
  await boss.createQueue("payout", { retryLimit: 0 });
  await boss.createQueue("apology");
  return boss;
}

/** Runs `fn` in a transaction, with what pg-boss needs to send a job in it. */
export async function transaction(fn) {
  const client = await pool.connect();
  try {
    await client.query("BEGIN");
    const result = await fn(client, { executeSql: (text, values) => client.query(text, values) });
    await client.query("COMMIT");
    return result;
  } catch (error) {
    await client.query("ROLLBACK");
    throw error;
  } finally {
    client.release();
  }
}
