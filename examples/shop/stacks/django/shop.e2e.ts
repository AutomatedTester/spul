// @live spul-daemon: a real Spul daemon runs the Django shop, its worker and its database, and drives it in a browser.
import { shopSuite } from "../../suite/suite.ts";

shopSuite({ package: "@spul/shop-django", url: "http://shop-django/" });
