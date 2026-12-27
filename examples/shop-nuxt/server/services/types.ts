import type { NodePgQueryResultHKT } from 'drizzle-orm/node-postgres'
import type { PgDatabase } from 'drizzle-orm/pg-core'
import type * as schema from '../database/schema'

/** The shop's database, or a transaction on it. */
export type Db = PgDatabase<NodePgQueryResultHKT, typeof schema>

/** The demo has one customer, who is always signed in: Sam Taylor. */
export const CUSTOMER_ID = 1
