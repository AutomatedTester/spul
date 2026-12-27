import { eq } from 'drizzle-orm'
import { formatMoney } from '#shared/utils/format'
import { orders } from '../database/schema'
import { getOrder } from './orders'
import type { Db } from './types'

export interface Email {
  to: string
  subject: string
  text: string
}

/** Emails an order's receipt, once: a job can run again after it has succeeded. */
export async function sendReceipt(
  db: Db,
  number: number,
  send: (email: Email) => Promise<unknown>,
  now: () => Date,
) {
  const order = await getOrder(db, number)
  if (order.receiptSent) return
  await send({
    to: order.email,
    subject: `Order ${number} confirmed`,
    text: [
      'Thank you for your order.',
      ...order.lines.map(line => `${line.quantity} × ${line.name}`),
      `You paid ${formatMoney(order.totalCents)} with your ${order.card.brand} ending ${order.card.last4}.`,
    ].join('\n'),
  })
  await db.update(orders).set({ receiptSentAt: now() }).where(eq(orders.number, number))
}
