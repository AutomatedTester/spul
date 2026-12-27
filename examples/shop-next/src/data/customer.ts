import "server-only";

import { eq } from "drizzle-orm";

import { db } from "@/db";
import { customers } from "@/db/schema";

// The shop has one customer, who is always signed in.
const SIGNED_IN = "sam@example.com";

export async function getCustomer() {
  const customer = await db.query.customers.findFirst({
    where: eq(customers.email, SIGNED_IN),
    with: { cards: { orderBy: (card, { asc }) => asc(card.id) } },
  });
  if (!customer) throw new Error(`There is no customer ${SIGNED_IN}`);
  return customer;
}
