// The shop's web server: it takes orders, and leaves the mail to the worker.

import { execFile } from "node:child_process";
import { createServer } from "node:http";
import { promisify } from "node:util";
import { Queue, Worker } from "bullmq";
import { Redis } from "ioredis";
import { connection, exports_, films, flows, follow, followed, mail, orders, stock, teller } from "./queue.mjs";

/** Takes exports off their queue by hand, a request at a time. */
const exporter = new Worker("exports", null, { connection });
const id = (job) => ({ job: job?.id });

/**
 * Does `fn` while what Redis answers is slow to get here. A worker is quicker
 * then: it has the job, and is done, before this process hears of its id.
 */
const slowly = async (fn) => {
  await mail.waitUntilReady();
  const { stream } = connection;
  stream.pause();
  // A process of its own, as a timer here is on the clock.
  const heard = promisify(execFile)(process.execPath, ["-e", "setTimeout(() => {}, 300)"], { env: {} });
  void heard.finally(() => stream.resume());
  return fn();
};

const pack = async (parts) => {
  const { job, children } = await flows.add({
    name: "pack",
    queueName: "orders",
    children: parts.map((part) => ({ name: "pick", queueName: "orders", data: { part } })),
  });
  return { job: job.id, children: children.map((it) => it.job.id) };
};

const routes = {
  "POST /orders": async ({ email }) => id(await mail.add("receipt", { email })),
  "POST /orders/slow": async ({ email }) => id(await slowly(() => mail.add("receipt", { email }))),
  "POST /newsletters/slow": async ({ emails }) => ({
    jobs: (await slowly(() => mail.addBulk(emails.map((email) => ({ name: "newsletter", data: { email } }))))).map((job) => job.id),
  }),
  "POST /newsletters": async ({ emails }) => ({
    jobs: (await mail.addBulk(emails.map((email) => ({ name: "newsletter", data: { email } })))).map((job) => job.id),
  }),
  // One for each customer, however often it is asked for.
  "POST /reminders": async ({ email, hours }) =>
    id(await mail.add("reminder", { email }, { jobId: `reminder-${email}`, delay: hours * 3_600_000 })),
  "POST /reminders/move": async ({ job, hours }) => (await mail.getJob(job)).changeDelay(hours * 3_600_000),
  "POST /reminders/now": async ({ job }) => (await mail.getJob(job)).promote(),
  "POST /reminders/now/slow": async ({ job }) => {
    const reminder = await mail.getJob(job);
    await slowly(() => reminder.promote());
  },
  "POST /reminders/cancel": async ({ job }) => mail.remove(job),
  "POST /drain": async () => mail.drain(true),
  // The latest price wins.
  "POST /prices": async ({ price }) =>
    id(await mail.add("price", { price }, { delay: 60_000, deduplication: { id: "price", ttl: 60_000, extend: true, replace: true } })),
  "POST /failures": async ({ email, delay }) => id(await mail.add("receipt", { email }, { backoff: { type: "fixed", delay } })),
  "POST /failures/retry/slow": async ({ job }) => {
    const failed = await mail.getJob(job);
    await slowly(() => failed.retry());
  },
  "POST /failures/retry": async ({ job }) => (await mail.getJob(job)).retry(),
  // An order is packed once each of its parts is picked.
  "POST /packages": async ({ parts }) => pack(parts),
  "POST /packages/slow": async ({ parts }) => slowly(() => pack(parts)),
  "POST /exports": async () => id(await exports_.add("export", {})),
  "POST /exports/run": async () => {
    const job = await exporter.getNextJob("web");
    await job.moveToCompleted("done", "web", false);
    return id(job);
  },
  // Its copy is on disk for now, and goes to a customer who is slow to fetch it later.
  "POST /exports/later": async () => {
    const job = await exporter.getNextJob("web");
    await job.moveToDelayed(Date.now() + 60_000, "web");
    return id(job);
  },
  "POST /exports/take": async () => id(await exporter.getNextJob("web")),
  "POST /exports/done": async ({ job }) => (await exports_.getJob(job)).moveToCompleted("done", "web", false).then(() => null),
  "POST /digest": async () => id(await orders.upsertJobScheduler("digest", { every: 3_600_000 }, { name: "digest" })),
  "POST /weekly": async ({ day }) => id(await orders.upsertJobScheduler("weekly", { pattern: `0 9 * * ${day}` }, { name: "weekly" })),
  "POST /weekly/stop": async () => orders.removeJobScheduler("weekly"),
  "POST /reminders/clean": async () => mail.clean(-86_400_000, 0, "delayed"),
  // The same customer can be on a list twice.
  "POST /reminders/all": async ({ emails }) => {
    const jobs = await mail.addBulk(emails.map((email) => ({ name: "reminder", data: { email }, opts: { jobId: `reminder-${email}` } })));
    return { jobs: jobs.map((job) => job.id) };
  },
  "POST /prices/all": async ({ prices }) =>
    void (await mail.addBulk(prices.map((price) => ({ name: "price", data: { price }, opts: { delay: 60_000, deduplication: { id: "price", replace: true } } })))),
  // What is packed again is not picked again.
  "POST /packages/again": async ({ order }) => {
    const pick = { name: "pick", queueName: "orders", data: {}, opts: { jobId: `pick-${order}` } };
    await flows.add({ name: "pack", queueName: "orders", opts: { jobId: `pack-${order}` }, children: [pick] });
  },
  "POST /packages/followed": async (_, request) => {
    follow(request.headers.traceparent);
    await followed.add({ name: "pack", queueName: "orders", opts: {}, children: [{ name: "pick", queueName: "orders", opts: {}, data: {} }] });
  },
  "POST /packages/cancel": async ({ job }) => (await orders.getJob(job)).remove(),
  "POST /packages/as-is": async ({ job }) => (await orders.getJob(job)).removeUnprocessedChildren(),
  "POST /packages/lost": async () => {
    const [job] = await orders.addBulk([{ name: "pick", data: {}, opts: { parent: { id: "gone", queue: "bull:orders" } } }]).catch(() => []);
    return id(job);
  },
  // The payment provider can tell the shop of a payment more than once.
  "POST /payments": async ({ order }) => id(await mail.add("receipt", { email: "ada@example.com" }, { jobId: `payment-${order}`, removeOnComplete: true })),
  "POST /payments/slow": async ({ order }) =>
    id(await slowly(() => mail.add("receipt", { email: "ada@example.com" }, { jobId: `payment-${order}`, removeOnComplete: true }))),
  "POST /gifts/daily": async () => id(await orders.upsertJobScheduler("gift", { every: 86_400_000 }, { name: "gift" })),
  "POST /gifts": async () => id(await orders.add("gift", {})),
  "POST /films": async () => id(await films.add("film", {})),
  "POST /stock": async ({ changes }) => {
    for (const change of changes) await stock.add("count", { change }, { deduplication: { id: "count", keepLastIfActive: true } });
  },
  "POST /tell": async () => id(await teller.add("tell", { shop: `http://127.0.0.1:${server.address().port}` })),
  "POST /told": async () => null,
  // The audit log is on a server that is down, which must stop nothing else.
  "POST /audit": async () => {
    const down = new Redis("redis://127.0.0.1:1", { maxRetriesPerRequest: null });
    const audit = new Queue("audit", { connection: down });
    for (const it of [down, audit]) it.on("error", () => {});
    audit.add("audited", {}).catch(() => {});
  },
};

const server = createServer(async (req, res) => {
  let body = "";
  for await (const chunk of req) body += chunk;
  res.setHeader("content-type", "application/json");
  try {
    const answer = await routes[`${req.method} ${req.url}`](JSON.parse(body), req);
    res.end(JSON.stringify(answer ?? null));
  } catch (error) {
    console.error(error);
    res.statusCode = 500;
    res.end(JSON.stringify({ error: error.message }));
  }
});
server.listen(Number(process.env.PORT), "127.0.0.1", () => console.log(`listening ${server.address().port}`));
