// @live spul-daemon: mounts the Next.js shop's component in a real browser.
import { orderSummaryTests } from "../../components/order-summary.ts";

orderSummaryTests("shop-next-order-summary", ({ subtotal, discount, vat, total }) => ({
  discountCode: discount?.code ?? null,
  totals: { subtotal, discountPercent: discount?.percent ?? null, discount: discount?.amount ?? 0, vat, total },
}));
