import { sql } from 'drizzle-orm'
import { fromDrizzle, type PgBoss } from 'pg-boss'
import type { Db } from './types'

const RECEIPT = 'order-receipt'

interface ReceiptJob {
  order: number
}

/** Makes the queue of receipts and works it. One that fails is tried again ten minutes later. */
export async function workReceipts(boss: PgBoss, send: (order: number) => Promise<void>) {
  await boss.createQueue(RECEIPT, { retryLimit: 5, retryDelay: 10 * 60, notify: true })
  await boss.work<ReceiptJob>(RECEIPT, async (jobs) => {
    for (const job of jobs) await send(job.data.order)
  })
}

/** Queues an order's receipt as part of the transaction that places it. */
export async function queueReceipt(boss: PgBoss, tx: Db, order: number) {
  await boss.send(RECEIPT, { order } satisfies ReceiptJob, { db: fromDrizzle(tx, sql) })
}
