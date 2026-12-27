// @live spul-daemon: a real Spul daemon runs the Next.js shop and drives it in a browser.
import { shopSuite } from "../../suite/suite.ts";

shopSuite({ package: "@spul/shop-next", url: "http://shop-next/" });
