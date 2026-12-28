// @live spul-daemon: a real Spul daemon runs the Rails shop with a bug in it and drives it in a browser.
import { pricingBug } from "../../suite/pricing-bug.ts";

// The lowest tier that the subtotal reaches, and not the best.
pricingBug(
  { package: "@spul/shop-rails", url: "http://shop-rails/" },
  {
    file: "examples/shop-rails/app/models/discount.rb",
    was: "order(minimum_subtotal_cents: :desc).first",
    now: "order(minimum_subtotal_cents: :asc).first",
  },
  // A basket without a code is asked about too, so the query is wrong before
  // anything on the page is, and comes first.
  /service:shop-rails's query SELECT "discounts".* while it answered GET \/basket: statement is ".*ASC.*"; the baseline .* had ".*DESC.*"/,
);
