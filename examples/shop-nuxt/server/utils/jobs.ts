import { PgBoss } from 'pg-boss'
import { workReceipts } from '../services/receiptQueue'
import { type Email, sendReceipt } from '../services/receipts'

async function sendEmail(email: Email) {
  const { mailUrl } = useRuntimeConfig()
  if (mailUrl) await $fetch(mailUrl, { method: 'POST', body: email, retry: 0, timeout: 10_000 })
  else console.info(`No mail provider, so not sent: “${email.subject}” to ${email.to}`)
}

async function start() {
  const boss = new PgBoss({ connectionString: process.env.DATABASE_URL, useListenNotify: true })
  boss.on('error', error => console.error('The job queue:', error))
  await boss.start()
  await workReceipts(boss, order => sendReceipt(useDb(), order, sendEmail, () => new Date()))
  return boss
}

let boss: ReturnType<typeof start> | undefined

/** The job queue, and the worker beside it, started once in each server. */
export const useJobs = () => (boss ??= start())

export async function stopJobs() {
  await (await boss)?.stop()
}
