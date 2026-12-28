// @live spul-daemon: a real Spul daemon runs the Next.js shop and drives it in a browser.
//
// Two equal runs can differ in one place, and no test fails for it: after
// paying, Next.js announces the order's page as "Order 1001 · Candlemaker
// Coffee" or as "Order 1001". It reads the title, or the heading when there is
// no title yet, and React sometimes shows the page a moment before its title.
// It was "Order 1001" in 8 of 27 runs, and in 6 of 14 on a real clock, so the
// virtual clock is not the cause.
import { shopSuite } from "../../suite/suite.ts";

shopSuite({ package: "@spul/shop-next", url: "http://shop-next/" });
