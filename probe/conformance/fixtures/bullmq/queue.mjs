// The shop's queues, as its web server and its worker both name them.

import { FlowProducer, Queue } from "bullmq";
import { Redis } from "ioredis";

/** A worker's commands wait for jobs, so it must never give one up. */
export const connection = new Redis(process.env.REDIS_URL, { maxRetriesPerRequest: null });

export const mail = new Queue("mail", {
  connection,
  defaultJobOptions: { attempts: 2, removeOnComplete: 100, removeOnFail: 500 },
});
export const exports_ = new Queue("exports", { connection });
export const orders = new Queue("orders", { connection });
export const films = new Queue("films", { connection });
export const stock = new Queue("stock", { connection });
export const teller = new Queue("teller", { connection });
export const flows = new FlowProducer({ connection });

/** Gives a job the context it is added in, as BullMQ's part for OpenTelemetry does. */
const context = { traceparent: undefined };
const span = { setSpanOnContext: () => context, addEvent() {}, setAttribute() {}, setAttributes() {}, recordException() {}, setStatus() {}, end() {} };
export const follow = (traceparent) => (context.traceparent = traceparent);
export const followed = new FlowProducer({
  connection,
  telemetry: {
    tracer: { startSpan: () => span },
    contextManager: { active: () => context, with: (_, fn) => fn(), getMetadata: () => JSON.stringify(context), fromMetadata: () => context },
  },
});
