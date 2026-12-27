import { fromPglite, PgBoss } from 'pg-boss'
import { expect, it, vi } from 'vitest'
import { queueReceipt, workReceipts } from '../../server/services/receiptQueue'
import { createDb } from './db'

it('tries a receipt that failed again ten minutes later', async () => {
  const { db, client, close } = await createDb()
  const boss = new PgBoss({ db: fromPglite(client), backend: 'pglite', useListenNotify: true })
  const send = vi.fn(async () => {
    throw new Error('the mail provider is down')
  })
  const readJob = async () => {
    const { rows } = await client.query(`select state, round(extract(epoch from start_after - now()) / 60)::int as minutes
      from pgboss.job where name = 'order-receipt'`)
    return rows
  }
  try {
    await boss.start()
    await workReceipts(boss, send)
    await db.transaction(tx => queueReceipt(boss, tx, 1001))
    await expect.poll(readJob, { timeout: 8000 }).toEqual([{ state: 'retry', minutes: 10 }])
    expect(send).toHaveBeenCalledExactlyOnceWith(1001)
  } finally {
    await boss.stop({ graceful: false })
    await close()
  }
}, 20_000)
