import "server-only";

import { and, desc, eq, sql } from "drizzle-orm";
import { fromDrizzle } from "pg-boss";
import { cache } from "react";

import { db } from "@/db";
import { baskets, orderLines, orders } from "@/db/schema";
import { type ReceiptJob, RECEIPTS } from "@/jobs/queue";
import { getSender } from "@/jobs/sender";
import { cardName, expiry, hasExpired } from "@/lib/cards";
import type { Delivery } from "@/lib/checkout-schema";

import { getBasket, lock } from "./basket";
import { getCustomer } from "./customer";

export type PlaceOrderResult =
  | { status: "placed"; number: number }
  | { status: "no-basket" }
  /** The basket's total is not the one the customer agreed to. */
  | { status: "changed" }
  | { status: "no-card" }
  | { status: "expired"; card: { name: string; expiry: string } };

/**
 * Pays for a basket and places its order. The order, the end of the basket and
 * the receipt's job are one transaction. Paying for the same basket again
 * gives back the order it made.
 */
export async function placeOrder({
  basketId,
  cardId,
  total,
  delivery,
}: {
  basketId: string;
  cardId: number;
  total: number;
  delivery: Delivery;
}): Promise<PlaceOrderResult> {
  const customer = await getCustomer();
  const jobs = await getSender();
  const now = new Date();

  return db.transaction(async (tx) => {
    if (!(await lock(basketId, tx))) {
      const [paid] = await tx
        .select({ number: orders.number })
        .from(orders)
        .where(
          and(
            eq(orders.basketId, basketId),
            eq(orders.customerId, customer.id),
          ),
        );
      return paid
        ? { status: "placed", number: paid.number }
        : { status: "no-basket" };
    }

    const basket = await getBasket(basketId, tx);
    if (!basket?.lines.length) return { status: "no-basket" };
    if (basket.totals.total !== total) return { status: "changed" };

    const card = customer.cards.find(({ id }) => id === cardId);
    if (!card) return { status: "no-card" };
    if (hasExpired(card, now)) {
      return {
        status: "expired",
        card: { name: cardName(card), expiry: expiry(card) },
      };
    }

    const { discountPercent, ...amounts } = basket.totals;
    const [{ number }] = await tx
      .insert(orders)
      .values({
        customerId: customer.id,
        basketId,
        placedAt: now,
        ...amounts,
        discountPercent,
        discountCode: discountPercent === null ? null : basket.discountCode,
        paidWith: cardName(card),
        deliveryName: delivery.name,
        deliveryAddress: delivery.address,
        deliveryTown: delivery.town,
        deliveryPostcode: delivery.postcode,
      })
      .returning({ number: orders.number });
    await tx.insert(orderLines).values(
      basket.lines.map(({ sku, name, price, quantity }) => ({
        orderNumber: number,
        sku,
        name,
        price,
        quantity,
      })),
    );
    await tx.delete(baskets).where(eq(baskets.id, basketId));
    await jobs.send(RECEIPTS, { orderNumber: number } satisfies ReceiptJob, {
      db: fromDrizzle(tx, sql),
    });
    return { status: "placed", number };
  });
}

/** The customer's orders, newest first. */
export async function getOrders() {
  const customer = await getCustomer();
  return db
    .select({
      number: orders.number,
      placedAt: orders.placedAt,
      total: orders.total,
    })
    .from(orders)
    .where(eq(orders.customerId, customer.id))
    .orderBy(desc(orders.number));
}

/** One of the customer's orders; nobody else's is found. */
export const getOrder = cache(async (number: number) => {
  const customer = await getCustomer();
  const order = await db.query.orders.findFirst({
    where: and(eq(orders.number, number), eq(orders.customerId, customer.id)),
    with: { lines: { orderBy: (line, { asc }) => asc(line.id) } },
  });
  return order && { ...order, email: customer.email };
});
