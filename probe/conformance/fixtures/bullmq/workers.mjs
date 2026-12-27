// What the shop does in the background: it sends the mail the web server queues, and packs.

import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { DelayedError, QueueEvents, WaitingChildrenError, Worker } from "bullmq";
import { connection, orders } from "./queue.mjs";

/** Has another program do something, for this long. */
const program = async (ms) => void (await promisify(execFile)(process.execPath, ["-e", `setTimeout(() => {}, ${ms})`], { env: {} }));

const mailer = new Worker(
  "mail",
  async (job, token) => {
    if (job.data.email?.startsWith("bounces")) throw new Error("the mailbox does not exist");
    // A mailbox that is full for now is tried again later, and that is no failure.
    if (job.data.email?.startsWith("full") && !job.data.later) {
      await job.updateData({ ...job.data, later: true });
      await job.moveToDelayed(Date.now() + 60_000, token);
      throw new DelayedError();
    }
    return { sent: job.data.email };
  },
  { connection },
);
/** Gifts are wrapped before they are packed, which the packer sees to itself. */
async function packGift(job, token) {
  if (!job.data.wrapping) {
    await job.updateData({ wrapping: true });
    const wrap = await orders.add("wrap", {}, { parent: { id: job.id, queue: job.queueQualifiedName } });
    await wrap.waitUntilFinished(wrapped);
    await orders.add("ribbon", {}, { parent: { id: job.id, queue: job.queueQualifiedName } });
  }
  if (await job.moveToWaitingChildren(token)) throw new WaitingChildrenError();
}
// From the first event on: one that comes just before BullMQ begins to listen is lost otherwise.
const wrapped = new QueueEvents("orders", { connection, lastEventId: "0" });
const packer = new Worker(
  "orders",
  async (job, token) => {
    if (job.name === "gift") return packGift(job, token);
    return job.name === "pack" ? Object.values(await job.getChildrenValues()) : job.data.part;
  },
  { connection, concurrency: 2 },
);
// A film takes longer to make than Redis lets a worker keep a job for without a word.
const films = new Worker("films", () => program(2_500), {
  connection,
  lockDuration: 1_000,
  stalledInterval: 500,
});
// Stock is counted again once for all the changes made while it is being counted.
const counter = new Worker("stock", () => program(300), { connection });
const teller = new Worker("teller", new URL("teller.cjs", import.meta.url), { connection });
for (const worker of [mailer, packer, films, counter, teller]) worker.on("error", (error) => console.error(error));
