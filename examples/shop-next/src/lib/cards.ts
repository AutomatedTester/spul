export interface Card {
  id: number;
  brand: string;
  last4: string;
  expiryMonth: number;
  expiryYear: number;
}

/** As "Visa ending 4242". */
export function cardName(card: Pick<Card, "brand" | "last4">) {
  return `${card.brand} ending ${card.last4}`;
}

/** As "12/2030". */
export function expiry(card: Pick<Card, "expiryMonth" | "expiryYear">) {
  return `${String(card.expiryMonth).padStart(2, "0")}/${card.expiryYear}`;
}

/** A card works until the end of the month it shows. */
export function hasExpired(
  card: Pick<Card, "expiryMonth" | "expiryYear">,
  now: Date,
) {
  // Date counts months from 0, so this is the first moment of the month after.
  return now.getTime() >= Date.UTC(card.expiryYear, card.expiryMonth, 1);
}
