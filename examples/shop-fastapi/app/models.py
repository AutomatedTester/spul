"""The tables. Amounts are whole pence."""

from datetime import UTC, datetime
from enum import StrEnum

from sqlalchemy import CheckConstraint, Column, DateTime, Identity, Integer, UniqueConstraint
from sqlmodel import Field, Relationship, SQLModel

MOST_OF_ONE = 99


def now() -> datetime:
    return datetime.now(UTC)


class Product(SQLModel, table=True):
    id: int | None = Field(default=None, primary_key=True)
    sku: str = Field(max_length=30, unique=True)
    slug: str = Field(max_length=50, unique=True)
    name: str = Field(max_length=100)
    description: str
    unit_cents: int


class Discount(SQLModel, table=True):
    """What a code takes off from some subtotal up. A code may have several."""

    __table_args__ = (UniqueConstraint("code", "min_subtotal_cents"),)

    id: int | None = Field(default=None, primary_key=True)
    code: str = Field(max_length=30)
    min_subtotal_cents: int = 0
    percent: int


class Customer(SQLModel, table=True):
    id: int | None = Field(default=None, primary_key=True)
    name: str = Field(max_length=100)
    email: str = Field(max_length=254, unique=True)


class Card(SQLModel, table=True):
    id: int | None = Field(default=None, primary_key=True)
    customer_id: int = Field(foreign_key="customer.id", index=True)
    brand: str = Field(max_length=20)
    last4: str = Field(max_length=4)
    expiry_month: int
    expiry_year: int

    @property
    def expiry(self) -> str:
        return f"{self.expiry_month:02}/{self.expiry_year}"

    @property
    def expired(self) -> bool:
        """A card works until the end of its month."""
        today = now()
        return (today.year, today.month) > (self.expiry_year, self.expiry_month)


class Cart(SQLModel, table=True):
    id: int | None = Field(default=None, primary_key=True)
    code: str | None = Field(default=None, max_length=30)
    created_at: datetime = Field(default_factory=now, sa_type=DateTime(timezone=True))

    items: list["CartItem"] = Relationship(
        back_populates="cart", sa_relationship_kwargs={"order_by": "CartItem.id", "cascade": "all, delete-orphan"}
    )
    order: "Order" = Relationship(back_populates="cart", sa_relationship_kwargs={"uselist": False})


class CartItem(SQLModel, table=True):
    __tablename__ = "cart_item"
    __table_args__ = (
        UniqueConstraint("cart_id", "product_id"),
        CheckConstraint(f"quantity BETWEEN 1 AND {MOST_OF_ONE}", name="quantity_in_range"),
    )

    id: int | None = Field(default=None, primary_key=True)
    cart_id: int = Field(default=None, foreign_key="cart.id", nullable=False)
    product_id: int = Field(default=None, foreign_key="product.id", nullable=False)
    quantity: int

    cart: Cart = Relationship(back_populates="items")
    product: Product = Relationship(sa_relationship_kwargs={"lazy": "joined", "innerjoin": True})


class Receipt(StrEnum):
    QUEUED = "queued"
    SENT = "sent"
    # The mail provider did not take it. It is tried again.
    FAILED = "failed"


class Order(SQLModel, table=True):
    """What was bought, as it was then: products and prices change later."""

    number: int | None = Field(default=None, sa_column=Column(Integer, Identity(start=1001), primary_key=True))
    # A cart is paid for once.
    cart_id: int = Field(foreign_key="cart.id", unique=True)
    customer_id: int = Field(foreign_key="customer.id", index=True)
    placed_at: datetime = Field(default_factory=now, sa_type=DateTime(timezone=True))

    name: str
    address: str
    town: str
    postcode: str = Field(max_length=8)

    card_brand: str = Field(max_length=20)
    card_last4: str = Field(max_length=4)

    subtotal_cents: int
    discount_code: str | None = Field(default=None, max_length=30)
    discount_percent: int = 0
    discount_cents: int = 0
    tax_cents: int
    total_cents: int

    receipt: str = Field(default=Receipt.QUEUED, max_length=10)

    cart: Cart = Relationship(back_populates="order")
    customer: Customer = Relationship()
    items: list["OrderItem"] = Relationship(sa_relationship_kwargs={"order_by": "OrderItem.id"})


class OrderItem(SQLModel, table=True):
    __tablename__ = "order_item"

    id: int | None = Field(default=None, primary_key=True)
    order_number: int = Field(default=None, foreign_key="order.number", nullable=False, index=True)
    sku: str = Field(max_length=30)
    name: str = Field(max_length=100)
    unit_cents: int
    quantity: int
