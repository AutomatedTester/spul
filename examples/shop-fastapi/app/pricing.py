"""What a cart comes to. A discount comes off first, then VAT is added to what
is left, and every percentage rounds half up."""

from collections.abc import Iterable, Sequence

from app.models import CartItem, Discount
from app.refusals import Refused
from app.schemas import AppliedDiscount, Quote, QuoteLine

VAT_PERCENT = 20


def percent_of(cents: int, percent: int) -> int:
    return (cents * percent + 50) // 100


def best_discount(code: str, tiers: Sequence[Discount], subtotal: int) -> Discount:
    """The most a code gives a subtotal, or why it gives nothing."""
    if not tiers:
        raise Refused(422, "unknown_code", code=code)
    earned = [tier for tier in tiers if tier.min_subtotal_cents <= subtotal]
    if not earned:
        least = min(tier.min_subtotal_cents for tier in tiers)
        raise Refused(422, "code_needs_more", code=code, min_subtotal_cents=least)
    return max(earned, key=lambda tier: tier.min_subtotal_cents)


def subtotal_of(items: Iterable[CartItem]) -> int:
    return sum(item.quantity * item.product.unit_cents for item in items)


def quote(items: Sequence[CartItem], discount: Discount | None = None) -> Quote:
    subtotal = subtotal_of(items)
    applied = None
    if discount:
        applied = AppliedDiscount(
            code=discount.code, percent=discount.percent, cents=percent_of(subtotal, discount.percent)
        )
    taxable = subtotal - (applied.cents if applied else 0)
    tax = percent_of(taxable, VAT_PERCENT)
    return Quote(
        lines=[
            QuoteLine(
                sku=item.product.sku, name=item.product.name, quantity=item.quantity, unit_cents=item.product.unit_cents
            )
            for item in items
        ],
        subtotal_cents=subtotal,
        discount=applied,
        tax_cents=tax,
        total_cents=taxable + tax,
    )
