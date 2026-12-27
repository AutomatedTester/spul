import { addItem } from "@/data/basket";
import { getProduct } from "@/data/catalogue";

/** Fills a basket with products by their slugs, and says which it is. */
export async function fill(quantities: Record<string, number>) {
  let id: string | undefined;
  for (const [slug, quantity] of Object.entries(quantities)) {
    ({ basketId: id } = await addItem(id, await idOf(slug), quantity));
  }
  return id!;
}

export async function idOf(slug: string) {
  const product = await getProduct(slug);
  if (!product) throw new Error(`There is no ${slug}`);
  return product.id;
}
