// @live spul-daemon: mounts the Vue shop's component in a real browser.
import { orderSummaryTests } from "../../components/order-summary.ts";

orderSummaryTests("shop-vue-order-summary", ({ subtotal, discount, vat, total }) => ({
  quote: {
    lines: [],
    subtotal_cents: subtotal,
    discount: discount && { code: discount.code, percent: discount.percent, cents: discount.amount },
    tax_cents: vat,
    total_cents: total,
  },
}));
