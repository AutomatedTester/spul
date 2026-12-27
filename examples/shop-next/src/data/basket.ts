import "server-only";

import { and, eq, sum } from "drizzle-orm";

import { db, type Transaction } from "@/db";
import { basketLines, baskets, discountTiers } from "@/db/schema";
import { type DiscountTier, priceBasket, type Totals } from "@/lib/pricing";

export const MAX_QUANTITY = 99;

export interface BasketLine {
  productId: number;
  slug: string;
  sku: string;
  name: string;
  price: number;
  quantity: number;
}

export interface Basket {
  id: string;
  lines: BasketLine[];
  discountCode: string | null;
  /** What the code needs, when the basket has fallen below its lowest tier. */
  discountNeeds: number | null;
  totals: Totals;
}

/** The basket, priced as it stands, or nothing when there is none. */
export async function getBasket(
  id: string | undefined,
  tx: Transaction | typeof db = db,
): Promise<Basket | null> {
  if (!id) return null;
  const basket = await tx.query.baskets.findFirst({
    where: eq(baskets.id, id),
    with: {
      lines: {
        with: { product: true },
        orderBy: (line, { asc }) => asc(line.id),
      },
    },
  });
  if (!basket) return null;

  const lines = basket.lines.map(({ quantity, product }) => ({
    productId: product.id,
    slug: product.slug,
    sku: product.sku,
    name: product.name,
    price: product.price,
    quantity,
  }));
  const tiers = basket.discountCode
    ? await tiersOf(basket.discountCode, tx)
    : [];
  const totals = priceBasket(lines, tiers);
  return {
    id: basket.id,
    lines,
    discountCode: basket.discountCode,
    discountNeeds:
      basket.discountCode && totals.discountPercent === null
        ? lowest(tiers)
        : null,
    totals,
  };
}

export async function countItems(id: string | undefined) {
  if (!id) return 0;
  const [row] = await db
    .select({ items: sum(basketLines.quantity).mapWith(Number) })
    .from(basketLines)
    .where(eq(basketLines.basketId, id));
  return row.items ?? 0;
}

/**
 * Adds to a basket, or starts one when there is none or it has been paid for.
 * Says which basket it was, and how many went in: a line holds 99 at most.
 */
export async function addItem(
  id: string | undefined,
  productId: number,
  quantity: number,
) {
  return db.transaction(async (tx) => {
    const open = id && (await lock(id, tx));
    const basketId = open ? id : crypto.randomUUID();
    if (!open) {
      await tx.insert(baskets).values({ id: basketId, createdAt: new Date() });
    }
    const line = lineOf(basketId, productId);
    const [found] = await tx.select().from(basketLines).where(line);
    const added = Math.min(quantity, MAX_QUANTITY - (found?.quantity ?? 0));
    if (!found) {
      await tx
        .insert(basketLines)
        .values({ basketId, productId, quantity: added });
    } else if (added > 0) {
      await tx
        .update(basketLines)
        .set({ quantity: found.quantity + added })
        .where(line);
    }
    return { basketId, added };
  });
}

/** Adds `change` to a line. One that falls below 1 goes. */
export async function changeQuantity(
  id: string,
  productId: number,
  change: 1 | -1,
) {
  await db.transaction(async (tx) => {
    if (!(await lock(id, tx))) return;
    const line = lineOf(id, productId);
    const [found] = await tx.select().from(basketLines).where(line);
    if (!found) return;
    const quantity = Math.min(found.quantity + change, MAX_QUANTITY);
    if (quantity < 1) await tx.delete(basketLines).where(line);
    else await tx.update(basketLines).set({ quantity }).where(line);
  });
}

export async function removeItem(id: string, productId: number) {
  await db.delete(basketLines).where(lineOf(id, productId));
}

export type DiscountResult =
  | { status: "applied" }
  | { status: "unknown" }
  | { status: "no-basket" }
  | { status: "needs"; minimumSubtotal: number };

/** Puts a code, in capitals, on the basket if it takes anything off. */
export async function applyDiscount(
  id: string,
  code: string,
): Promise<DiscountResult> {
  return db.transaction(async (tx) => {
    const tiers = await tiersOf(code, tx);
    if (tiers.length === 0) return { status: "unknown" };
    const basket = (await lock(id, tx)) ? await getBasket(id, tx) : null;
    if (!basket?.lines.length) return { status: "no-basket" };
    if (priceBasket(basket.lines, tiers).discountPercent === null) {
      return { status: "needs", minimumSubtotal: lowest(tiers) };
    }
    await tx
      .update(baskets)
      .set({ discountCode: code })
      .where(eq(baskets.id, id));
    return { status: "applied" };
  });
}

export async function removeDiscount(id: string) {
  await db
    .update(baskets)
    .set({ discountCode: null })
    .where(eq(baskets.id, id));
}

/**
 * Holds the basket until the transaction ends, so that it is not changed while
 * it is being paid for. False when there is no such basket.
 */
export async function lock(id: string, tx: Transaction) {
  const [row] = await tx
    .select({ id: baskets.id })
    .from(baskets)
    .where(eq(baskets.id, id))
    .for("update");
  return row !== undefined;
}

function lineOf(basketId: string, productId: number) {
  return and(
    eq(basketLines.basketId, basketId),
    eq(basketLines.productId, productId),
  );
}

function tiersOf(
  code: string,
  tx: Transaction | typeof db,
): Promise<DiscountTier[]> {
  return tx.select().from(discountTiers).where(eq(discountTiers.code, code));
}

function lowest(tiers: DiscountTier[]) {
  return Math.min(...tiers.map((tier) => tier.minimumSubtotal));
}
