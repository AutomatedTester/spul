// @live spul-daemon: a real Spul daemon runs the Nuxt shop and drives it in a browser.
import { shopSuite } from "../../suite/suite.ts";

shopSuite({ package: "@spul/shop-nuxt", url: "http://shop-nuxt/" });
