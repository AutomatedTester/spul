from fastapi import APIRouter
from sqlmodel import col, select

from app.api.customers import current_customer
from app.db import SessionDep
from app.models import Order
from app.refusals import Refused
from app.schemas import (
    AppliedDiscount,
    Delivery,
    Email,
    Id,
    OneOrder,
    OrderRead,
    Orders,
    OrderSummary,
    PaidWith,
    QuoteLine,
)

router = APIRouter(prefix="/orders", tags=["orders"])


def read_order(order: Order) -> OrderRead:
    assert order.number is not None
    discount = None
    if order.discount_code:
        discount = AppliedDiscount(code=order.discount_code, percent=order.discount_percent, cents=order.discount_cents)
    return OrderRead(
        number=order.number,
        placed_at=order.placed_at,
        lines=[QuoteLine.model_validate(item, from_attributes=True) for item in order.items],
        subtotal_cents=order.subtotal_cents,
        discount=discount,
        tax_cents=order.tax_cents,
        total_cents=order.total_cents,
        card=PaidWith(brand=order.card_brand, last4=order.card_last4),
        delivery=Delivery.model_validate(order),
        email=Email(to=order.customer.email, status=order.receipt),
    )


@router.get("")
def orders(session: SessionDep) -> Orders:
    customer = current_customer(session)
    found = session.exec(select(Order).where(Order.customer_id == customer.id).order_by(col(Order.number).desc()))
    return Orders(orders=[OrderSummary.model_validate(order) for order in found])


@router.get("/{number}")
def order(number: Id, session: SessionDep) -> OneOrder:
    customer = current_customer(session)
    found = session.get(Order, number)
    if not found or found.customer_id != customer.id:
        raise Refused(404, "unknown_order")
    return OneOrder(order=read_order(found))
