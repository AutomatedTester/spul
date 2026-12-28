"""The catalogue, the discount codes and Sam"""

import sqlalchemy as sa
from alembic import op

revision = "0002"
down_revision = "0001"
branch_labels = None
depends_on = None

PRODUCTS = [
    {
        "sku": "BEANS-250",
        "slug": "house-blend-beans",
        "name": "House blend beans, 250 g",
        "unit_cents": 850,
        "description": "Chocolate and hazelnut, roasted in small batches every Tuesday.",
    },
    {
        "sku": "MUG",
        "slug": "enamel-mug",
        "name": "Enamel mug",
        "unit_cents": 1200,
        "description": "Holds 350 ml, survives a campfire, and chips with character.",
    },
    {
        "sku": "FILTERS-100",
        "slug": "paper-filters",
        "name": "Paper filters, pack of 100",
        "unit_cents": 450,
        "description": "Unbleached cones for one to four cups.",
    },
    {
        "sku": "GRINDER",
        "slug": "hand-grinder",
        "name": "Hand grinder",
        "unit_cents": 3995,
        "description": "Steel burrs, eighteen settings, and no batteries.",
    },
]
DISCOUNTS = [
    {"code": "WELCOME10", "min_subtotal_cents": 0, "percent": 10},
    {"code": "BULK", "min_subtotal_cents": 5000, "percent": 5},
    {"code": "BULK", "min_subtotal_cents": 10000, "percent": 10},
]
CARDS = [
    {"brand": "Visa", "last4": "4242", "expiry_month": 12, "expiry_year": 2030},
    {"brand": "Mastercard", "last4": "4444", "expiry_month": 8, "expiry_year": 2028},
    {"brand": "Visa", "last4": "0005", "expiry_month": 11, "expiry_year": 2025},
]


def table(name: str, *columns: str) -> sa.TableClause:
    return sa.table(name, *(sa.column(column) for column in columns))


def upgrade() -> None:
    op.bulk_insert(table("product", *PRODUCTS[0]), PRODUCTS)
    op.bulk_insert(table("discount", *DISCOUNTS[0]), DISCOUNTS)
    customer = table("customer", "id", "name", "email")
    sam = op.get_bind().scalar(
        customer.insert().values(name="Sam Taylor", email="sam@example.com").returning(customer.c.id)
    )
    op.bulk_insert(table("card", "customer_id", *CARDS[0]), [{"customer_id": sam, **card} for card in CARDS])


def downgrade() -> None:
    # Fails once something here is in a cart or an order, which keep it.
    for name in ("card", "customer", "discount", "product"):
        op.execute(table(name).delete())
