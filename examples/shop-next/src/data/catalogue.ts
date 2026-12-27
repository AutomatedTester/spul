import "server-only";

import { asc } from "drizzle-orm";
import { cacheLife, cacheTag } from "next/cache";

import { db } from "@/db";
import { products } from "@/db/schema";
import { matches } from "@/lib/search";

export type Product = Awaited<ReturnType<typeof getProducts>>[number];

/** The whole catalogue. It changes a few times a year, so it is kept for an hour. */
async function getProducts() {
  "use cache";
  cacheLife("hours");
  cacheTag("products");
  return db.select().from(products).orderBy(asc(products.position));
}

export async function searchProducts(query: string) {
  return (await getProducts()).filter((product) => matches(product, query));
}

export async function getProduct(slug: string) {
  return (await getProducts()).find((product) => product.slug === slug);
}
