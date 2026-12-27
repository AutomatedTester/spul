// @live spul-daemon: a real Spul daemon serves the React shop's build and drives it in a browser, in front of the checkout's services.
import { shopSuite } from "../../suite/suite.ts";

// The checkout's cart service answers /api, on the origin the app is served from.
shopSuite({ package: "@spul/shop-react", url: "http://cart/" });
