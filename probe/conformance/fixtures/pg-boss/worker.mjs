// The shop's worker: it sends the mail the web server queues.

import { openQueue, pool } from "./queue.mjs";

const boss = await openQueue();

// One that cannot be made is given up by hand, and the customer told so.
await boss.work("invoice", async ([job]) => {
  await boss.fail("invoice", job.id, { message: "no such order" });
  const told = await boss.send("apology", job.data);
  while ((await boss.getJobById("apology", told)).state !== "completed") {
    await new Promise((resolve) => setImmediate(resolve));
  }
});
await boss.work("apology", async () => {});
await boss.work("receipt", async ([job]) => {
  if (job.data.email.startsWith("bounces")) throw new Error("the mailbox does not exist");
  await pool.query("UPDATE orders SET receipt_sent = true WHERE id = $1", [job.data.order]);
});
// Paid and done with in one transaction, or neither.
await boss.work("payout", { transactional: true }, async ([job], db) => {
  await db.executeSql("INSERT INTO orders (email, receipt_sent) VALUES ($1, true)", [job.data.email]);
  await boss.complete("payout", job.id, null, { db });
});
await boss.work("undelivered", async ([job]) => {
  await pool.query("INSERT INTO undelivered (email) VALUES ($1)", [job.data.email]);
});
await boss.work("reminder", async () => {
  throw new Error("the mail server is down");
});
console.log("listening 0");
