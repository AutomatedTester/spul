// @live spul-daemon: mounts the React shop's component in a real browser.
import { orderSummaryTests } from "../../components/order-summary.ts";

orderSummaryTests("shop-react-order-summary", ({ subtotal, discount, vat, total }) => ({
  caption: "Order summary",
  quote: {
    lines: [],
    subtotal_cents: subtotal,
    discount: discount && { code: discount.code, percent: discount.percent, cents: discount.amount },
    tax_cents: vat,
    total_cents: total,
  },
}));
