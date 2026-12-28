// @live spul-daemon: a real Spul daemon runs the Rails shop's production build and drives it in a browser.
import { shopSuite } from "../../suite/suite.ts";

shopSuite({ package: "@spul/shop-rails", url: "http://shop-rails/" });
