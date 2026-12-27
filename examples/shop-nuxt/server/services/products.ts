import { and, asc, eq, sql } from 'drizzle-orm'
import { products } from '../database/schema'
import { Refusal } from './refusal'
import type { Db } from './types'

const columns = {
  sku: products.sku,
  slug: products.slug,
  name: products.name,
  description: products.description,
  unitCents: products.unitCents,
}

/** The products with each word of `search` somewhere in their name or description. */
export function findProducts(db: Db, search = '') {
  const words = search.split(/\s+/).filter(Boolean)
  return db.select(columns)
    .from(products)
    .where(and(...words.map(word =>
      sql`strpos(lower(${products.name} || ' ' || ${products.description}), lower(${word})) > 0`,
    )))
    .orderBy(asc(products.id))
}

export async function getProduct(db: Db, slug: string) {
  const [product] = await db.select(columns).from(products).where(eq(products.slug, slug))
  if (!product) throw new Refusal(404, { reason: 'unknown_product' })
  return product
}
