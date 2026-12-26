// Runs the cart service: `node src/server.ts`.
//
// Reads PORT (0 picks a free one), DATABASE_URL, SPUL_SERVICE_PRICING_URL
// (where pricing is) and, optionally, MAIL_URL (a mail provider that takes
// a POST of {to, subject, text}). Serves the web client from WEB_DIR
// (../dist/web by default, where the package's build puts it). Finds the jobs
// an earlier run left, then listens, and prints "cart listening on <url>"
// once it accepts connections. Its periodic work, order-email-retry, retries failed
// receipts every ORDER_EMAIL_RETRY_MS (10 minutes by default).
import { createServer } from "node:http";
import { join } from "node:path";
import pg from "pg";
import { handler, orderEmail } from "./app.ts";
import { Pricing } from "./pricing.ts";
import { Queue } from "./queue.ts";

function required(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`the cart service needs ${name}`);
  return value;
}

const pool = new pg.Pool({ connectionString: required("DATABASE_URL"), max: 8 });
const now = () => new Date();
const queue = new Queue(pool, { "order-email": orderEmail({ pool, now }, process.env["MAIL_URL"] || undefined) }, now);
const pricing = new Pricing(required("SPUL_SERVICE_PRICING_URL"));
const web = process.env["WEB_DIR"] || join(import.meta.dirname, "../../dist/web");
const server = createServer(handler({ web, pool, pricing, queue, now }));

await queue.recover();

const retryEvery = Number(process.env["ORDER_EMAIL_RETRY_MS"] ?? 600_000);
const retry = setInterval(() => {
  queue.retryFailed().catch((error: unknown) => console.error("order-email-retry failed:", error));
}, retryEvery);

server.listen(Number(process.env["PORT"] ?? 4001), "127.0.0.1", () => {
  const address = server.address();
  if (typeof address !== "object" || !address) throw new Error("the cart service has no address");
  console.log(`cart listening on http://127.0.0.1:${address.port}`);
  queue.kick().catch((error: unknown) => console.error("the queue failed:", error));
});

function stop(): void {
  clearInterval(retry);
  server.close();
  server.closeAllConnections();
  void pool.end();
}
process.once("SIGTERM", stop);
process.once("SIGINT", stop);
