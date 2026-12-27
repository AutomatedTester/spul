import { and, asc, desc, eq } from 'drizzle-orm'
import type { Checkout } from '#shared/utils/checkout'
import { cards, customers, orderLines, orders } from '../database/schema'
import { findOpen, lock, price } from './basket'
import { Refusal } from './refusal'
import { CUSTOMER_ID, type Db } from './types'

type CardRow = typeof cards.$inferSelect

const expiryOf = (card: CardRow) => `${String(card.expiryMonth).padStart(2, '0')}/${card.expiryYear}`

/** A card works until the end of its month. */
export function hasExpired(card: Pick<CardRow, 'expiryMonth' | 'expiryYear'>, now: Date): boolean {
  return now.getTime() >= Date.UTC(card.expiryYear, card.expiryMonth, 1)
}

export async function listCards(db: Db, now: Date) {
  const rows = await db.select().from(cards).where(eq(cards.customerId, CUSTOMER_ID)).orderBy(asc(cards.id))
  return rows.map(card => ({
    id: card.id,
    brand: card.brand,
    last4: card.last4,
    expiry: expiryOf(card),
    expired: hasExpired(card, now),
  }))
}

async function orderFor(db: Db, basketId: string): Promise<number | undefined> {
  const [order] = await db.select({ number: orders.number }).from(orders).where(eq(orders.basketId, basketId))
  return order?.number
}

/**
 * Pays for a basket, and gives the number of its order. A basket that has been
 * paid for gives the order it became. `queueReceipt` runs in the same
 * transaction, so that an order and its receipt are kept or lost together.
 */
export function placeOrder(
  db: Db,
  basketId: string | undefined,
  { cardId, totalCents, ...delivery }: Checkout,
  now: Date,
  queueReceipt: (tx: Db, order: number) => Promise<unknown>,
): Promise<number> {
  return db.transaction(async (tx) => {
    await lock(tx, basketId)
    const paid = basketId && await orderFor(tx, basketId)
    if (paid) return paid

    const open = await findOpen(tx, basketId)
    const basket = open && await price(tx, open)
    if (!open || !basket?.lines.length) throw new Refusal(409, { reason: 'basket_empty' })

    if (basket.totalCents !== totalCents) throw new Refusal(409, { reason: 'total_changed' })

    const [card] = await tx.select().from(cards)
      .where(and(eq(cards.id, cardId), eq(cards.customerId, CUSTOMER_ID)))
    if (!card) throw new Refusal(422, { reason: 'unknown_card' })
    if (hasExpired(card, now)) {
      throw new Refusal(402, {
        reason: 'card_expired',
        card: `${card.brand} ending ${card.last4}`,
        expiry: expiryOf(card),
      })
    }

    const [order] = await tx.insert(orders).values({
      basketId: open.id,
      customerId: CUSTOMER_ID,
      cardId: card.id,
      deliveryName: delivery.name,
      deliveryAddress: delivery.address,
      deliveryTown: delivery.town,
      deliveryPostcode: delivery.postcode,
      subtotalCents: basket.subtotalCents,
      discountCode: basket.discount?.code,
      discountPercent: basket.discount?.percent ?? 0,
      discountCents: basket.discount?.cents ?? 0,
      vatCents: basket.vatCents,
      totalCents: basket.totalCents,
      placedAt: now,
    }).returning({ number: orders.number })
    const { number } = order!
    await tx.insert(orderLines).values(basket.lines.map(line => ({ orderNumber: number, ...line })))
    await queueReceipt(tx, number)
    return number
  })
}

export function listOrders(db: Db) {
  return db.select({ number: orders.number, placedAt: orders.placedAt, totalCents: orders.totalCents })
    .from(orders)
    .where(eq(orders.customerId, CUSTOMER_ID))
    .orderBy(desc(orders.number))
}

export async function getOrder(db: Db, number: number) {
  const [row] = await db.select({ order: orders, card: cards, email: customers.email })
    .from(orders)
    .innerJoin(cards, eq(cards.id, orders.cardId))
    .innerJoin(customers, eq(customers.id, orders.customerId))
    .where(and(eq(orders.number, number), eq(orders.customerId, CUSTOMER_ID)))
  if (!row) throw new Refusal(404, { reason: 'unknown_order' })
  const { order, card, email } = row
  const lines = await db.select({
    sku: orderLines.sku,
    name: orderLines.name,
    quantity: orderLines.quantity,
    unitCents: orderLines.unitCents,
  }).from(orderLines).where(eq(orderLines.orderNumber, number)).orderBy(asc(orderLines.id))
  return {
    number: order.number,
    placedAt: order.placedAt,
    lines,
    subtotalCents: order.subtotalCents,
    discount: order.discountCode === null
      ? null
      : { code: order.discountCode, percent: order.discountPercent, cents: order.discountCents },
    vatCents: order.vatCents,
    totalCents: order.totalCents,
    card: { brand: card.brand, last4: card.last4 },
    delivery: {
      name: order.deliveryName,
      address: order.deliveryAddress,
      town: order.deliveryTown,
      postcode: order.deliveryPostcode,
    },
    email,
    receiptSent: order.receiptSentAt !== null,
  }
}
