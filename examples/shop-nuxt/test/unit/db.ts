import { fileURLToPath } from 'node:url'
import { PGlite } from '@electric-sql/pglite'
import { drizzle } from 'drizzle-orm/pglite'
import { migrate } from 'drizzle-orm/pglite/migrator'
import * as schema from '../../server/database/schema'
import type { Db } from '../../server/services/types'

const migrationsFolder = fileURLToPath(new URL('../../server/database/migrations', import.meta.url))

/** A new database as the migrations leave it: the catalogue, the codes and Sam's cards. */
export async function createDb(): Promise<{ db: Db, client: PGlite, close: () => Promise<void> }> {
  const client = new PGlite()
  const db = drizzle({ client, schema })
  await migrate(db, { migrationsFolder })
  return { db: db as unknown as Db, client, close: () => client.close() }
}
