// The shop's web server: it takes orders, and leaves the mail to the worker.

import { createServer } from "node:http";
import { openQueue, pool, transaction } from "./queue.mjs";

const boss = await openQueue();

const parcels = (email) => [
  { ref: "first", name: "receipt", data: { email, note: "it's on its way" } },
  { ref: "second", name: "receipt", data: { email }, dependsOn: ["first"] },
];

const slowly = {
  async executeSql(text, values) {
    await pool.query("SELECT pg_sleep(0.3)");
    return pool.query(text, values);
  },
};

const routes = {
  // An order and its receipt's job are saved together, or not at all.
  "POST /orders": async ({ email, declined }) =>
    transaction(async (client, db) => {
      const { rows } = await client.query("INSERT INTO orders (email) VALUES ($1) RETURNING id", [email]);
      const job = await boss.send("receipt", { order: rows[0].id, email }, { db });
      if (declined) throw new Error("the card was declined");
      return { order: rows[0].id, job };
    }),
  // The mail of an order that comes in two parcels, the second after the first.
  "POST /parcels": async ({ email }) => boss.flow(parcels(email)),
  "POST /parcels/saved": async ({ email }) =>
    transaction(async (_client, db) => {
      const parts = await boss.flow(parcels(email), { db });
      await boss.findJobs("receipt", { id: parts.first, db });
      return parts;
    }),
  "POST /payouts": async ({ email }) => ({ job: await boss.send("payout", { email }) }),
  "POST /reminders": async ({ email, hours }) => ({
    job: await boss.send("reminder", { email }, { startAfter: hours * 3600, singletonKey: email }),
  }),
  "POST /reminders/move": async ({ email, hours }) => boss.update("reminder", { email }, { singletonKey: email, startAfter: hours * 3600 }),
  "POST /reminders/cancel": async ({ job }) => boss.cancel("reminder", job),
  "POST /newsletters": async ({ emails }) => ({
    result: await boss.insert("receipt", emails.map((email) => ({ data: { email } }))),
  }),
  // Thought better of before it was saved.
  "POST /reminders/regret": async ({ email }) =>
    transaction(async (_client, db) => {
      const job = await boss.send("reminder", { email }, { db });
      await boss.cancel("reminder", job, { db });
      return { job };
    }),
  "POST /reminders/skip": async ({ job }) => boss.complete("reminder", job, null, { includeQueued: true }),
  // The copy of a receipt has the receipt's own id, so the last copy makes way
  // for it. The customer does not wait for a database that is slow to save it.
  "POST /receipts/copy": async ({ id, email, keep }) => {
    if (!keep) await boss.deleteJob("receipt", id);
    void boss.send("receipt", { email }, { id, db: slowly });
    return { id };
  },
  // Two of one id, which pg-boss takes neither of.
  "POST /reminders/pair": async ({ id, email }) => boss.insert("reminder", [{ id, data: { email } }, { id, data: { email } }]),
  // Asked for twice, by an id of the page's own: pg-boss takes only the first.
  "POST /reminders/once": async ({ id, email, hours = 0 }) => ({ job: await boss.send("reminder", { email }, { id, startAfter: hours * 3600 }) }),
  "POST /receipts/retry": async ({ job }) => boss.retry("receipt", job),
  // A route the hosting's own scheduler calls, in place of a worker.
  "POST /invoices": async ({ email }) => ({ job: await boss.send("invoice", { email }) }),
  // The day's takings, added up each minute.
  "POST /takings": async () => {
    await boss.createQueue("takings");
    await boss.schedule("takings", "* * * * *");
    return {};
  },
  "POST /exports": async () => ({ job: await boss.send("export", {}) }),
  "POST /exports/run": async () => {
    const jobs = await boss.fetch("export", { batchSize: 10 });
    for (const job of jobs) await boss.complete("export", job.id);
    return { ran: jobs.length };
  },
  "POST /exports/abandon": async () => {
    const [job] = await boss.fetch("export");
    return transaction((_client, db) => boss.fail("export", job.id, { message: "too large" }, { db }));
  },
};

const server = createServer(async (req, res) => {
  let body = "";
  for await (const chunk of req) body += chunk;
  res.setHeader("content-type", "application/json");
  try {
    const answer = await routes[`${req.method} ${req.url}`](JSON.parse(body));
    res.end(JSON.stringify(answer));
  } catch (error) {
    res.statusCode = 402;
    res.end(JSON.stringify({ error: error.message }));
  }
});
server.listen(Number(process.env.PORT), "127.0.0.1", () => console.log(`listening ${server.address().port}`));
