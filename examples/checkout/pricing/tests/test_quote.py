import pytest

from pricing.quote import Product, QuoteError, Tier, quote

PRODUCTS = {
    "BEANS-250": Product("BEANS-250", "House blend beans, 250 g", 850, "house-blend-beans", ""),
    "MUG": Product("MUG", "Enamel mug", 1200, "enamel-mug", ""),
    "GRINDER": Product("GRINDER", "Hand grinder", 3995, "hand-grinder", ""),
}


def refusal(*args, **kwargs):
    with pytest.raises(QuoteError) as e:
        quote(*args, **kwargs)
    return e.value.body


def test_lines_are_priced_and_vat_is_added():
    q = quote([{"sku": "BEANS-250", "quantity": 2}, {"sku": "MUG", "quantity": 1}], PRODUCTS)
    assert q["lines"] == [
        {"sku": "BEANS-250", "name": "House blend beans, 250 g", "quantity": 2, "unit_cents": 850, "line_cents": 1700},
        {"sku": "MUG", "name": "Enamel mug", "quantity": 1, "unit_cents": 1200, "line_cents": 1200},
    ]
    assert q["subtotal_cents"] == 2900
    assert q["discount"] is None
    assert q["tax_cents"] == 580
    assert q["total_cents"] == 3480
    assert q["currency"] == "GBP"


def test_an_empty_cart_costs_nothing():
    q = quote([], PRODUCTS)
    assert (q["subtotal_cents"], q["tax_cents"], q["total_cents"]) == (0, 0, 0)


def test_the_highest_tier_the_subtotal_reaches_applies():
    q = quote([{"sku": "GRINDER", "quantity": 2}], PRODUCTS, code="BULK", tiers=[Tier(5000, 5), Tier(10000, 10)])
    assert q["subtotal_cents"] == 7990
    assert q["discount"] == {"code": "BULK", "percent": 5, "cents": 400}
    assert q["tax_cents"] == 1518
    assert q["total_cents"] == 9108


def test_amounts_round_half_up_to_the_penny():
    # 10% of 850 is 85; VAT on 765 is 153. 10% of 1995 would be 199.5.
    q = quote([{"sku": "BEANS-250", "quantity": 1}], PRODUCTS, code="WELCOME10", tiers=[Tier(0, 10)])
    assert q["discount"]["cents"] == 85
    assert q["tax_cents"] == 153
    q = quote([{"sku": "X", "quantity": 1}], {"X": Product("X", "X", 1995, "x", "")}, code="WELCOME10", tiers=[Tier(0, 10)])
    assert q["discount"]["cents"] == 200


def test_an_unknown_code_is_refused():
    assert refusal([{"sku": "MUG", "quantity": 1}], PRODUCTS, code="NOPE", tiers=[]) == {"error": "unknown_code", "code": "NOPE"}


def test_a_code_below_its_lowest_tier_says_how_much_more_is_needed():
    body = refusal([{"sku": "MUG", "quantity": 1}], PRODUCTS, code="BULK", tiers=[Tier(5000, 5), Tier(10000, 10)])
    assert body == {"error": "code_needs_more", "code": "BULK", "min_subtotal_cents": 5000}


def test_an_unknown_product_is_refused():
    assert refusal([{"sku": "TEAPOT", "quantity": 1}], PRODUCTS) == {"error": "unknown_sku", "sku": "TEAPOT"}


@pytest.mark.parametrize("quantity", [0, 100, 1.5, "2", True, None])
def test_quantities_are_whole_numbers_from_1_to_99(quantity):
    assert refusal([{"sku": "MUG", "quantity": quantity}], PRODUCTS)["error"] == "bad_lines"


def test_a_product_appears_once():
    body = refusal([{"sku": "MUG", "quantity": 1}, {"sku": "MUG", "quantity": 2}], PRODUCTS)
    assert body == {"error": "bad_lines", "detail": "MUG appears more than once"}
