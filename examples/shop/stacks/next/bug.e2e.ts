// @live spul-daemon: a real Spul daemon runs the Next.js shop with a bug in it and drives it in a browser.
import { pricingBug } from "../../suite/pricing-bug.ts";

// A migration has the best tier under another code.
pricingBug(
  { package: "@spul/shop-next", url: "http://shop-next/" },
  {
    file: "examples/shop-next/drizzle/0001_catalogue.sql",
    was: "('BULK', 10000, 10)",
    now: "('BULK100', 10000, 10)",
  },
  /because service:shop-next's query select .*discount_tiers.* while it answered POST \/basket: rows is 1, was 2/,
);
