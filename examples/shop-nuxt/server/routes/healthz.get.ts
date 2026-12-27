import { sql } from 'drizzle-orm'

/** Ready once the database answers and receipts can be queued. */
export default defineEventHandler(async () => {
  await Promise.all([useDb().execute(sql`select 1`), useJobs()])
  return { ok: true }
})
