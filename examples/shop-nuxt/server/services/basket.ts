import { and, asc, eq, sql } from 'drizzle-orm'
import { type CodeProblem, MAX_QUANTITY } from '#shared/utils/basket'
import { basketItems, baskets, discountTiers, orders, products } from '../database/schema'
import { type PricedLine, subtotalOf, tierFor, total, type Totals } from './pricing'
import { Refusal } from './refusal'
import { CUSTOMER_ID, type Db } from './types'

export interface Basket extends Totals {
  lines: PricedLine[]
  /** The code it was given, whether or not it takes anything off now. */
  code: string | null
  codeProblem: CodeProblem | null
}

export interface OpenBasket {
  id: string
  code: string | null
}

const empty = (): Basket => ({ lines: [], code: null, codeProblem: null, ...total([], null) })

/** The basket with this id, unless there is none or it has been paid for. */
export async function findOpen(db: Db, id: string | undefined): Promise<OpenBasket | undefined> {
  if (id === undefined) return undefined
  const [basket] = await db.select({ id: baskets.id, code: baskets.code, order: orders.number })
    .from(baskets)
    .leftJoin(orders, eq(orders.basketId, baskets.id))
    .where(eq(baskets.id, id))
  return basket && basket.order === null ? { id: basket.id, code: basket.code } : undefined
}

/** Holds the basket until the transaction ends, so that changes to it and
 * payments for it take turns. */
export async function lock(tx: Db, id: string | undefined) {
  if (id !== undefined) {
    await tx.select({ id: baskets.id }).from(baskets).where(eq(baskets.id, id)).for('update')
  }
}

export async function price(db: Db, basket: OpenBasket): Promise<Basket> {
  const lines = await db.select({
    sku: products.sku,
    name: products.name,
    quantity: basketItems.quantity,
    unitCents: products.unitCents,
  })
    .from(basketItems)
    .innerJoin(products, eq(products.id, basketItems.productId))
    .where(eq(basketItems.basketId, basket.id))
    .orderBy(asc(basketItems.id))
  if (basket.code === null) {
    return { lines, code: null, codeProblem: null, ...total(lines, null) }
  }
  const tiers = await db.select().from(discountTiers).where(eq(discountTiers.code, basket.code))
  const found = tierFor(basket.code, subtotalOf(lines), tiers)
  return 'reason' in found
    ? { lines, code: basket.code, codeProblem: found, ...total(lines, null) }
    : { lines, code: basket.code, codeProblem: null, ...total(lines, found) }
}

export async function readBasket(db: Db, id: string | undefined): Promise<Basket> {
  const basket = await findOpen(db, id)
  return basket ? price(db, basket) : empty()
}

/** Changes the basket, if there is still one to change. */
function changeBasket(
  db: Db,
  id: string | undefined,
  change: (tx: Db, basket: OpenBasket) => Promise<unknown>,
): Promise<Basket> {
  return db.transaction(async (tx) => {
    await lock(tx, id)
    const basket = await findOpen(tx, id)
    if (!basket) return empty()
    await change(tx, basket)
    return readBasket(tx, basket.id)
  })
}

/** Adds to the basket, or to a new one when there is none, and says which. */
export function addToBasket(
  db: Db,
  id: string | undefined,
  { sku, quantity }: { sku: string, quantity: number },
  now: Date,
): Promise<{ id: string, basket: Basket }> {
  return db.transaction(async (tx) => {
    const [product] = await tx.select({ id: products.id }).from(products).where(eq(products.sku, sku))
    if (!product) throw new Refusal(404, { reason: 'unknown_product' })
    await lock(tx, id)
    let basket = await findOpen(tx, id)
    if (!basket) {
      basket = { id: crypto.randomUUID(), code: null }
      await tx.insert(baskets).values({ ...basket, customerId: CUSTOMER_ID, createdAt: now })
    }
    const mine = and(eq(basketItems.basketId, basket.id), eq(basketItems.productId, product.id))
    const [held] = await tx.select({ quantity: basketItems.quantity }).from(basketItems).where(mine)
    if ((held?.quantity ?? 0) + quantity > MAX_QUANTITY) {
      throw new Refusal(422, { reason: 'too_many' })
    }
    if (held) {
      await tx.update(basketItems).set({ quantity: held.quantity + quantity }).where(mine)
    } else {
      await tx.insert(basketItems).values({ basketId: basket.id, productId: product.id, quantity })
    }
    return { id: basket.id, basket: await price(tx, basket) }
  })
}

const itemOf = (basket: OpenBasket, sku: string) => and(
  eq(basketItems.basketId, basket.id),
  sql`${basketItems.productId} in (select ${products.id} from ${products} where ${products.sku} = ${sku})`,
)

/** One fewer than one takes the line away. */
export function changeQuantity(db: Db, id: string | undefined, sku: string, by: number) {
  return changeBasket(db, id, async (tx, basket) => {
    const mine = itemOf(basket, sku)
    const [held] = await tx.select({ quantity: basketItems.quantity }).from(basketItems).where(mine)
    if (!held) return
    const quantity = Math.min(held.quantity + by, MAX_QUANTITY)
    if (quantity < 1) await tx.delete(basketItems).where(mine)
    else await tx.update(basketItems).set({ quantity }).where(mine)
  })
}

export function removeLine(db: Db, id: string | undefined, sku: string) {
  return changeBasket(db, id, (tx, basket) => tx.delete(basketItems).where(itemOf(basket, sku)))
}

export function applyCode(db: Db, id: string | undefined, code: string) {
  return changeBasket(db, id, async (tx, basket) => {
    const { codeProblem } = await price(tx, { ...basket, code })
    if (codeProblem) throw new Refusal(422, codeProblem)
    await tx.update(baskets).set({ code }).where(eq(baskets.id, basket.id))
  })
}

export function removeCode(db: Db, id: string | undefined) {
  return changeBasket(db, id, (tx, basket) =>
    tx.update(baskets).set({ code: null }).where(eq(baskets.id, basket.id)))
}
