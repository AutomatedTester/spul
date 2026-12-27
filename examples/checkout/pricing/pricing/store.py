"""The pricing database: the catalogue and the discount codes' tiers."""

from .quote import Product, Tier


class Store:
    def __init__(self, pool):
        self._pool = pool

    async def ready(self):
        return await self._pool.fetchval("SELECT true")

    async def products(self):
        rows = await self._pool.fetch("SELECT sku, name, unit_cents, slug, description FROM products ORDER BY position")
        return [Product(**r) for r in rows]

    async def tiers(self, code):
        rows = await self._pool.fetch(
            "SELECT min_subtotal_cents, percent FROM discount_tiers WHERE code = $1 ORDER BY min_subtotal_cents",
            code,
        )
        return [Tier(r["min_subtotal_cents"], r["percent"]) for r in rows]
