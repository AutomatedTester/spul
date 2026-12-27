import type { PgBoss } from "pg-boss";

import { type ReceiptJob, RECEIPTS } from "./queue";
import { sendReceipt } from "./send-receipt";

/** Runs the shop's jobs as they are queued. */
export async function work(boss: PgBoss) {
  await boss.work<ReceiptJob>(RECEIPTS, async ([job]) => {
    const { orderNumber } = job.data;
    try {
      await sendReceipt(job.data);
      console.log(`Sent the receipt for order ${orderNumber}`);
    } catch (error) {
      console.error(`No receipt for order ${orderNumber} yet:`, error);
      throw error;
    }
  });
}
