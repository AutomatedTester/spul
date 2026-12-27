/** Whether each word typed is somewhere in the product's name or description. */
export function matches(
  product: { name: string; description: string },
  query: string,
) {
  const text = `${product.name} ${product.description}`.toLowerCase();
  return query
    .toLowerCase()
    .split(/\s+/)
    .every((word) => text.includes(word));
}
