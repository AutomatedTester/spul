import enum
from datetime import datetime

from sqlalchemy import DateTime, Enum, ForeignKey, Index, func, text
from sqlalchemy.orm import Mapped, mapped_column, relationship

from .extensions import db

# The largest number a Postgres integer holds.
MAX_INT = 2_147_483_647


class Reason(enum.StrEnum):
    DAMAGED = "damaged"
    UNWANTED = "unwanted"
    WRONG_ITEM = "wrong_item"


class Status(enum.StrEnum):
    LABEL_PENDING = "label_pending"
    AWAITING_PARCEL = "awaiting_parcel"
    RECEIVED = "received"


def values(kind: type[enum.StrEnum]) -> list[str]:
    return [member.value for member in kind]


OPEN = text("status <> 'received'")


class Return(db.Model):
    __tablename__ = "returns"
    # An order has one return under way at a time.
    __table_args__ = (Index("uq_returns_open_order", "order_number", unique=True, postgresql_where=OPEN, sqlite_where=OPEN),)

    id: Mapped[int] = mapped_column(primary_key=True)
    order: Mapped[int] = mapped_column("order_number")
    email: Mapped[str]
    reason: Mapped[Reason] = mapped_column(Enum(Reason, name="return_reason", values_callable=values))
    status: Mapped[Status] = mapped_column(
        Enum(Status, name="return_status", values_callable=values),
        default=Status.LABEL_PENDING,
        server_default=Status.LABEL_PENDING.value,
    )
    label_url: Mapped[str | None]
    created_at: Mapped[datetime] = mapped_column(DateTime(timezone=True), server_default=func.now())
    received_at: Mapped[datetime | None] = mapped_column(DateTime(timezone=True))

    items: Mapped[list["ReturnItem"]] = relationship(
        order_by="ReturnItem.sku", cascade="all, delete-orphan", passive_deletes=True, lazy="selectin"
    )


class ReturnItem(db.Model):
    __tablename__ = "return_items"

    return_id: Mapped[int] = mapped_column(ForeignKey("returns.id", ondelete="CASCADE"), primary_key=True)
    sku: Mapped[str] = mapped_column(primary_key=True)
    quantity: Mapped[int]
