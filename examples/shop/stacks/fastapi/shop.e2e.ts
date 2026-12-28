// @live spul-daemon: a real Spul daemon runs the FastAPI shop, its worker and its database, and drives it in a browser.
import { shopSuite } from "../../suite/suite.ts";

shopSuite({ package: "@spul/shop-fastapi", url: "http://shop-fastapi/" });
