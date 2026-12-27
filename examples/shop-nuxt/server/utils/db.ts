import { drizzle } from 'drizzle-orm/node-postgres'
import pg from 'pg'
import * as schema from '../database/schema'

function connect() {
  const connectionString = process.env.DATABASE_URL
  if (!connectionString) throw new Error('The shop needs DATABASE_URL')
  const pool = new pg.Pool({ connectionString })
  // An idle connection the server closes is replaced by the next query.
  pool.on('error', error => console.error('A database connection was lost:', error.message))
  return drizzle({ client: pool, schema })
}

let db: ReturnType<typeof connect> | undefined

export const useDb = () => (db ??= connect())

export async function closeDb() {
  await db?.$client.end()
  db = undefined
}
