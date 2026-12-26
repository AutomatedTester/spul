"""Pricing a cart's lines: pure, so it is tested without a database.

Amounts are whole pence. A discount comes off the subtotal, then VAT is
added to what is left. Every percentage rounds half up to the penny.
"""

from dataclasses import dataclass

VAT_PERCENT = 20
CURRENCY = "GBP"
MAX_QUANTITY = 99


@dataclass(frozen=True)
class Product:
    sku: str
    name: str
    unit_cents: int
    slug: str
    description: str


@dataclass(frozen=True)
class Tier:
    """One tier of a discount code: its percent applies from a subtotal."""

    min_subtotal_cents: int
    percent: int


class QuoteError(Exception):
    """A quote the service refuses, with the JSON body that says why."""

    def __init__(self, body):
        super().__init__(body)
        self.body = body


def percent_of(cents, percent):
    """`percent` of `cents`, rounded half up to the penny."""
    return (cents * percent + 50) // 100


def _check_lines(lines):
    if not isinstance(lines, list):
        raise QuoteError({"error": "bad_lines", "detail": "lines is a list of {sku, quantity}"})
    seen = set()
    for line in lines:
        if not isinstance(line, dict) or not isinstance(line.get("sku"), str):
            raise QuoteError({"error": "bad_lines", "detail": "each line has a sku"})
        quantity = line.get("quantity")
        if type(quantity) is not int or not 1 <= quantity <= MAX_QUANTITY:
            raise QuoteError({"error": "bad_lines", "detail": f"{line['sku']}: quantity is a whole number from 1 to {MAX_QUANTITY}"})
        if line["sku"] in seen:
            raise QuoteError({"error": "bad_lines", "detail": f"{line['sku']} appears more than once"})
        seen.add(line["sku"])


def _discount(code, tiers, subtotal):
    if code is None:
        return None
    if not tiers:
        raise QuoteError({"error": "unknown_code", "code": code})
    reached = [t for t in tiers if t.min_subtotal_cents <= subtotal]
    if not reached:
        lowest = min(t.min_subtotal_cents for t in tiers)
        raise QuoteError({"error": "code_needs_more", "code": code, "min_subtotal_cents": lowest})
    tier = max(reached, key=lambda t: t.min_subtotal_cents)
    return {"code": code, "percent": tier.percent, "cents": percent_of(subtotal, tier.percent)}


def quote(lines, products, code=None, tiers=()):
    """Prices `lines` ([{sku, quantity}]) from `products` (by sku).

    `tiers` are the tiers of `code`, as the store returned them; an empty
    list means the code is unknown.
    """
    _check_lines(lines)
    priced = []
    for line in lines:
        product = products.get(line["sku"])
        if product is None:
            raise QuoteError({"error": "unknown_sku", "sku": line["sku"]})
        priced.append(
            {
                "sku": product.sku,
                "name": product.name,
                "quantity": line["quantity"],
                "unit_cents": product.unit_cents,
                "line_cents": product.unit_cents * line["quantity"],
            }
        )
    subtotal = sum(line["line_cents"] for line in priced)
    discount = _discount(code, list(tiers), subtotal)
    taxable = subtotal - (discount["cents"] if discount else 0)
    tax = percent_of(taxable, VAT_PERCENT)
    return {
        "lines": priced,
        "subtotal_cents": subtotal,
        "discount": discount,
        "tax_cents": tax,
        "total_cents": taxable + tax,
        "currency": CURRENCY,
    }
