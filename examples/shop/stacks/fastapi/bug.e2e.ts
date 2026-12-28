// @live spul-daemon: a real Spul daemon runs the FastAPI shop with a bug in it and drives it in a browser.
import { pricingBug } from "../../suite/pricing-bug.ts";

// Only the lowest tier of a code is read, as if each code had one.
pricingBug(
  { package: "@spul/shop-fastapi", url: "http://shop-fastapi/" },
  {
    file: "examples/shop-fastapi/app/carts.py",
    was: "select(Discount).where(Discount.code == code)).all()",
    now: "select(Discount).where(Discount.code == code).order_by(Discount.min_subtotal_cents).limit(1)).all()",
  },
  /because service:shop-fastapi's query SELECT .* FROM discount .* while it answered PUT \/api\/carts\/1\/code: rows is 1, was 2/,
);
