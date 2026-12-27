import { eq } from "drizzle-orm";

import { db } from "@/db";
import { orders } from "@/db/schema";
import { Receipt } from "@/emails/receipt";
import { sendMail } from "@/lib/mail";

import type { ReceiptJob } from "./queue";

/** Emails an order's receipt, once however often the job runs. */
export async function sendReceipt({ orderNumber }: ReceiptJob) {
  const order = await db.query.orders.findFirst({
    where: eq(orders.number, orderNumber),
    with: {
      customer: true,
      lines: { orderBy: (line, { asc }) => asc(line.id) },
    },
  });
  if (!order) throw new Error(`There is no order ${orderNumber}`);
  if (order.receiptSentAt) return;

  await sendMail({
    to: order.customer.email,
    subject: `Your receipt for order ${order.number}`,
    body: <Receipt order={order} />,
    idempotencyKey: `receipt-${order.number}`,
  });
  await db
    .update(orders)
    .set({ receiptSentAt: new Date() })
    .where(eq(orders.number, orderNumber));
}
