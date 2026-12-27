export const VAT_PERCENT = 20;

export interface DiscountTier {
  minimumSubtotal: number;
  percent: number;
}

export interface Totals {
  subtotal: number;
  /** The tier that applies, or none. */
  discountPercent: number | null;
  discount: number;
  vat: number;
  total: number;
}

/** A percentage of an amount in whole pence, rounded half up. */
export function percentOf(pence: number, percent: number) {
  return Math.floor((pence * percent + 50) / 100);
}

/** The highest tier the subtotal reaches. */
export function tierFor(tiers: DiscountTier[], subtotal: number) {
  return tiers
    .filter((tier) => tier.minimumSubtotal <= subtotal)
    .reduce<DiscountTier | null>(
      (best, tier) =>
        !best || tier.minimumSubtotal > best.minimumSubtotal ? tier : best,
      null,
    );
}

/** What a basket costs: the discount comes off first, then VAT goes on. */
export function priceBasket(
  lines: { price: number; quantity: number }[],
  tiers: DiscountTier[] = [],
): Totals {
  const subtotal = lines.reduce(
    (sum, line) => sum + line.price * line.quantity,
    0,
  );
  const discountPercent = tierFor(tiers, subtotal)?.percent ?? null;
  const discount = percentOf(subtotal, discountPercent ?? 0);
  const vat = percentOf(subtotal - discount, VAT_PERCENT);
  return {
    subtotal,
    discountPercent,
    discount,
    vat,
    total: subtotal - discount + vat,
  };
}
